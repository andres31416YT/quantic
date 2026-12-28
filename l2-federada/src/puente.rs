//! Puente con la cadena base (`docs/l2/federada.md` § 5 y § 6), **solo para regtest** por ahora.
//!
//! Arma y comprueba las transacciones de la cadena base que mueven el QTIC de la L2, con la hoja
//! 0x03 que ya existe:
//!
//! - **Salida puente:** `{ k de los n miembros } O { k_r del consejo Y older(T_r) }`.
//! - **Depósito** de una cuenta: `{ k de los n miembros } O { la cuenta Y older(T_d) }`.
//! - **Transacción de lote** (versión 2): gasta la salida puente vigente y los depósitos que barre,
//!   paga los retiros del lote y crea la salida puente nueva. Lleva la raíz del lote en la
//!   extensión `0x0002`.
//! - **Emergencia** (versión 1): el consejo gasta la salida puente pasado `T_r` sin lotes.
//!
//! Lo que hay que saber de la cadena llega por [`Hechos`]. Este módulo no habla con ningún nodo.
//!
//! **Invariante:** el valor de la salida puente nunca es menor que lo que debe la L2: la suma de
//! los saldos más los depósitos barridos que todavía no se acreditaron ([`Puente::deuda`]). Un
//! lote que lo rompería no se arma, y un verificador lo rechaza.
//!
//! La tarifa de la cadena base de cada transacción de lote sale del **sobrante** de la salida
//! puente (lo que excede la deuda, que aporta la federación al crearla). Nunca sale del saldo de
//! los usuarios: si el sobrante no alcanza, el lote no se arma.

use std::collections::BTreeMap;

use quantic_consensus::params::{ChainParams, Network};
use quantic_crypto::{hybrid, ids};
use quantic_primitives::{
    Amount, Encodable, Extension, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_script::{
    Leaf,
    leaf::{PolicyLeaf, policy_key_hash, single_commitment},
    verify::{SEQUENCE_DISABLE_FLAG, SEQUENCE_MASK, SEQUENCE_TYPE_FLAG},
};
use quantic_wallet::policy;
use thiserror::Error;

use crate::{
    CONFIRMACIONES_DEPOSITO, CONFIRMACIONES_MIN, CadenaBase, Configuracion, Estado, Lote,
    LoteError, MAX_REORG,
    lote::EncabezadoLote,
    tx::{Firmada, Tx},
};

/// Federación decidida (D1): 11 de 15.
pub const K_DECIDIDO: u8 = 11;
/// Miembros de la federación decididos (D1).
pub const N_DECIDIDO: usize = 15;
/// Consejo de recuperación decidido (D2): 5 de 7.
pub const K_CONSEJO_DECIDIDO: u8 = 5;
/// Miembros del consejo decididos (D2).
pub const N_CONSEJO_DECIDIDO: usize = 7;
/// `T_r` decidido (D3): 15 188 unidades de 512 s, 90 días y 4 minutos, por tiempo.
pub const T_R_DECIDIDO: u32 = SEQUENCE_TYPE_FLAG | 15_188;
/// `T_d` decidido (D4): 2 363 unidades de 512 s, 14 días y 4 minutos, por tiempo.
pub const T_D_DECIDIDO: u32 = SEQUENCE_TYPE_FLAG | 2_363;
/// Una salida más chica que esto no se retransmite (la misma cota que usa la cartera).
pub const MINIMO_SALIDA: u64 = 1_000;
/// D5: el costo en la cadena base de barrer un depósito (o de pagar un retiro) tiene que ser
/// menor que el 1 % de su monto.
pub const COSTO_MAXIMO_POR_CIEN: u64 = 1;

/// Monto mínimo de un retiro con la tasa `tasa` (quanta/vB): su salida tiene que costar menos
/// del 1 % (D5), y nunca menos de [`MINIMO_SALIDA`].
pub fn minimo_retiro(tasa: u64) -> u64 {
    let bytes = TxOut::pay(Amount(0), Hash48([0; 48])).to_bytes().len() as u64;
    Puente::minimo(bytes, tasa)
}

/// Etiqueta de [`huella_lote`].
const ETIQUETA_HUELLA: &str = "QTC-L2-HUELLA-v1";

/// Huella de la transacción del lote `numero`: todo menos los testigos y el valor de la salida
/// puente nueva (la última). Dos transacciones con la misma huella llevan el mismo lote (misma
/// raíz en la extensión), gastan las mismas salidas en el mismo orden y pagan los mismos
/// retiros: solo difieren en la tarifa y el cambio del puente, y como gastan la misma salida
/// puente, en la cadena solo se puede confirmar una (`docs/l2/federada.md` § 11, salida D).
/// `None` si la transacción no tiene salidas.
pub fn huella_lote(numero: u64, tx: &Transaction) -> Option<Hash48> {
    let mut t = tx.clone();
    t.outputs.last_mut()?.value = Amount(0);
    for i in &mut t.inputs {
        i.witness = Witness::default();
    }
    Some(quantic_crypto::hash::tagged(
        ETIQUETA_HUELLA,
        &[&numero.to_le_bytes(), &t.to_bytes()],
    ))
}

/// Bytes que ocupa en el testigo cada firmante de una hoja 0x03: llaves y firmas Schnorr y
/// ML-DSA-87.
const BYTES_FIRMANTE: usize = 32 + 2592 + 64 + 4627;

/// Lo que el puente necesita saber de la cadena base, según el nodo que se consulta.
pub trait Hechos {
    /// Confirmaciones de la transacción `txid` en la cadena activa. `None` si no está en ningún
    /// bloque de esa cadena (en la mempool, perdida en una reorganización o desconocida).
    fn confirmaciones(&self, txid: &Hash48) -> Option<u32>;
    /// La salida `o` si sigue sin gastar, ni en la cadena ni en la mempool, con las
    /// confirmaciones de la transacción que la creó.
    fn sin_gastar(&self, o: &OutPoint) -> Option<(TxOut, u32)>;
    /// La salida `o` tal como la creó su transacción, gastada o no.
    fn salida(&self, o: &OutPoint) -> Option<TxOut>;
}

/// Por qué el puente no arma o no acepta algo.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum PuenteError {
    /// Los parámetros no son válidos para esa red.
    #[error("parámetros del puente: {0}")]
    Parametros(String),
    /// El lote de la L2 no vale.
    #[error("lote: {0}")]
    Lote(#[from] LoteError),
    /// Un depósito que se quiere barrer no está, ya se gastó o no es de esa cuenta.
    #[error("el depósito {0} no está sin gastar en la dirección de esa cuenta")]
    DepositoAusente(String),
    /// Un depósito que ya se barrió o ya se acreditó.
    #[error("el depósito {0} ya se barrió o se acreditó")]
    DepositoYaBarrido(String),
    /// Un depósito con muy pocas confirmaciones, o tan viejo que el reembolso vence antes de
    /// que el barrido tenga sus confirmaciones.
    #[error("el depósito {0} no se puede barrer ahora: {1}")]
    FueraDePlazo(String, String),
    /// Un monto que no cubre su costo en la cadena base (D5), o por debajo del mínimo.
    #[error("monto {monto} demasiado chico: el mínimo ahora es {minimo}")]
    MontoChico {
        /// Lo pedido.
        monto: u64,
        /// Lo mínimo con la tarifa de ahora.
        minimo: u64,
    },
    /// Un depósito de la L2 que no corresponde a un barrido: otra cuenta u otro monto.
    #[error("el depósito acreditado {0} no cuadra con su barrido (cuenta o monto)")]
    NoCuadra(String),
    /// La salida puente nueva quedaría por debajo de lo que debe la L2.
    #[error("el puente quedaría con {queda} y la L2 debe {debe}")]
    Insolvente {
        /// Valor de la salida puente nueva.
        queda: u128,
        /// Deuda de la L2 después del lote.
        debe: u128,
    },
    /// Faltan firmas.
    #[error("hay {tiene} firmas válidas y hacen falta {pide}")]
    FirmasInsuficientes {
        /// Firmantes distintos.
        tiene: usize,
        /// Umbral.
        pide: usize,
    },
    /// Una llave que no está en la hoja que se gasta.
    #[error("esa llave no puede firmar este gasto")]
    NoFirmante,
    /// Una transacción publicada que no es la que corresponde al lote.
    #[error("la transacción publicada no corresponde al lote: {0}")]
    TxNoCorresponde(String),
    /// La transacción de lote todavía no tiene las confirmaciones que pide un verificador.
    #[error("la transacción de lote tiene {tiene:?} confirmaciones y hacen falta {pide}")]
    SinConfirmar {
        /// Las que tiene.
        tiene: Option<u32>,
        /// [`CONFIRMACIONES_MIN`].
        pide: u32,
    },
    /// Una cuenta sin forma de pago (no debería pasar).
    #[error("no se pudo armar: {0}")]
    Armado(String),
}

fn texto(o: &OutPoint) -> String {
    format!("{}:{}", hex::encode(o.txid.0), o.vout)
}

/// Parámetros de un puente.
#[derive(Clone, Debug)]
pub struct Parametros {
    /// Llaves de la federación.
    pub federacion: Vec<hybrid::PublicKey>,
    /// Firmas de la federación que hacen falta.
    pub k: u8,
    /// Llaves del consejo de recuperación: ninguna puede ser de la federación.
    pub consejo: Vec<hybrid::PublicKey>,
    /// Firmas del consejo que hacen falta.
    pub k_consejo: u8,
    /// `older` de la emergencia (formato de `sequence`).
    pub t_r: u32,
    /// `older` del reembolso de un depósito (formato de `sequence`).
    pub t_d: u32,
    /// Confirmaciones del barrido antes de acreditar.
    pub c_dep: u32,
    /// Cuenta de la L2 que cobra las tarifas de la L2.
    pub cuenta_tarifas: Hash48,
}

/// Un `older` válido: bit 31 a cero, solo bits del tipo y del valor, y valor > 0.
fn older_valido(v: u32) -> bool {
    v & SEQUENCE_DISABLE_FLAG == 0
        && v & !(SEQUENCE_TYPE_FLAG | SEQUENCE_MASK) == 0
        && v & SEQUENCE_MASK > 0
}

impl Parametros {
    /// `older` en bloques, aproximado si va por tiempo (`target_spacing` de la red).
    pub fn bloques(older: u32, red: &ChainParams) -> u64 {
        let v = u64::from(older & SEQUENCE_MASK);
        if older & SEQUENCE_TYPE_FLAG == 0 {
            v
        } else {
            v.saturating_mul(512) / red.target_spacing.max(1)
        }
    }

    /// Comprueba los parámetros para la red `red`.
    ///
    /// - En mainnet no hay puente (el diseño es solo para testnet y regtest).
    /// - En testnet, solo lo decidido: 11-de-15, consejo 5-de-7, `T_r` 90 días, `T_d` 14 días
    ///   y `C_dep` 30.
    /// - En regtest se permiten otros umbrales y plazos en bloques (para poder probar la
    ///   emergencia y el reembolso), pero nunca menos confirmaciones que
    ///   [`CONFIRMACIONES_MIN`], ni llaves compartidas con el consejo, ni un `T_d` que no deje
    ///   barrer a tiempo.
    pub fn comprobar(&self, red: &ChainParams) -> Result<(), PuenteError> {
        let mal = |m: &str| Err(PuenteError::Parametros(m.to_string()));
        match red.network {
            Network::Mainnet => return mal("el puente de la L2 no se usa en mainnet"),
            Network::Testnet => {
                let decidido = self.k == K_DECIDIDO
                    && self.federacion.len() == N_DECIDIDO
                    && self.k_consejo == K_CONSEJO_DECIDIDO
                    && self.consejo.len() == N_CONSEJO_DECIDIDO
                    && self.t_r == T_R_DECIDIDO
                    && self.t_d == T_D_DECIDIDO
                    && self.c_dep == CONFIRMACIONES_DEPOSITO;
                if !decidido {
                    return mal("en testnet solo valen los parámetros decididos (D1 a D4)");
                }
            }
            Network::Regtest => {}
        }
        if self.c_dep < CONFIRMACIONES_MIN {
            return mal("C_dep tiene que ser al menos 21");
        }
        if !older_valido(self.t_r) || !older_valido(self.t_d) {
            return mal("T_r y T_d tienen que ser `older` válidos");
        }
        if policy::multisig(self.k, &self.federacion).is_none()
            || policy::multisig(self.k_consejo, &self.consejo).is_none()
        {
            return mal("umbral imposible, más de 16 llaves o llaves repetidas");
        }
        let fed: Vec<Hash48> = self.federacion.iter().map(policy_key_hash).collect();
        if self
            .consejo
            .iter()
            .any(|c| fed.contains(&policy_key_hash(c)))
        {
            return mal("el consejo no puede compartir llaves con la federación (D2)");
        }
        let margen = u64::from(self.c_dep) + u64::from(MAX_REORG) + 1;
        if Self::bloques(self.t_d, red) <= margen {
            return mal("T_d no deja tiempo para barrer y confirmar antes del reembolso");
        }
        Ok(())
    }

    /// Hoja normal (`k` de los `n` miembros): la misma en el puente y en los depósitos.
    fn hoja_federacion(&self) -> PolicyLeaf {
        PolicyLeaf {
            k: self.k,
            keys: self.federacion.iter().map(policy_key_hash).collect(),
            after: None,
            older: None,
            hashlock: None,
        }
    }

    /// Hojas de la salida puente: (normal, emergencia).
    pub fn hojas_puente(&self) -> (PolicyLeaf, PolicyLeaf) {
        let emergencia = PolicyLeaf {
            k: self.k_consejo,
            keys: self.consejo.iter().map(policy_key_hash).collect(),
            after: None,
            older: Some(self.t_r),
            hashlock: None,
        };
        (self.hoja_federacion(), emergencia)
    }

    /// Compromiso de la salida puente. Es siempre el mismo: cada lote crea una salida nueva con
    /// este compromiso, y su reloj de `older` empieza de cero.
    pub fn compromiso_puente(&self) -> Hash48 {
        let (a, b) = self.hojas_puente();
        policy::tree2(&a, &b).0
    }

    /// Hojas de la dirección de depósito de `cuenta`: (normal, reembolso).
    pub fn hojas_deposito(&self, cuenta: &Hash48) -> (PolicyLeaf, PolicyLeaf) {
        let reembolso = PolicyLeaf {
            k: 1,
            keys: vec![*cuenta],
            after: None,
            older: Some(self.t_d),
            hashlock: None,
        };
        (self.hoja_federacion(), reembolso)
    }

    /// Compromiso de la dirección de depósito de `cuenta`.
    pub fn compromiso_deposito(&self, cuenta: &Hash48) -> Hash48 {
        let (a, b) = self.hojas_deposito(cuenta);
        policy::tree2(&a, &b).0
    }

    /// Id de la federación: el compromiso de la salida puente (cambia si cambia cualquier
    /// llave, umbral o plazo).
    pub fn id(&self) -> Hash48 {
        self.compromiso_puente()
    }
}

/// Compromiso de una salida que solo puede gastar `cuenta` (hoja 0x03 1-de-1, sin plazos). Es
/// adonde paga la emergencia a cada cuenta según el último estado publicado.
pub fn compromiso_de_cuenta(cuenta: &Hash48) -> Hash48 {
    single_commitment(&Leaf::Policy(PolicyLeaf {
        k: 1,
        keys: vec![*cuenta],
        after: None,
        older: None,
        hashlock: None,
    }))
}

/// Un depósito que se barre: dónde está, cuánto vale y de qué cuenta es.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deposito {
    /// Salida de la cadena base.
    pub origen: OutPoint,
    /// Quanta.
    pub valor: u64,
    /// Cuenta de la L2 que lo hizo (la de su dirección de depósito).
    pub cuenta: Hash48,
}

/// Un depósito ya barrido, a la espera de acreditarse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Barrido {
    /// El depósito.
    pub deposito: Deposito,
    /// Transacción de lote que lo barrió.
    pub tx: Hash48,
}

/// Un gasto de la cadena base que falta firmar: la transacción sin testigos, lo que gasta y la
/// hoja y su prueba por entrada.
#[derive(Clone, Debug)]
pub struct Gasto {
    /// La transacción, con los testigos vacíos.
    pub tx: Transaction,
    /// Las salidas que gasta, en el orden de las entradas.
    pub gastadas: Vec<TxOut>,
    hojas: Vec<(PolicyLeaf, Vec<Hash48>)>,
}

impl Gasto {
    /// Firma de una llave: su índice en la hoja y una firma parcial por entrada.
    pub fn firmar(&self, sk: &hybrid::SecretKey) -> Result<(usize, Vec<Vec<u8>>), PuenteError> {
        let kh = policy_key_hash(&sk.public());
        let mut indice = None;
        let mut partes = Vec::with_capacity(self.hojas.len());
        for (i, (hoja, _)) in self.hojas.iter().enumerate() {
            let pos = hoja
                .keys
                .iter()
                .position(|k| *k == kh)
                .ok_or(PuenteError::NoFirmante)?;
            if indice.is_some_and(|p| p != pos) {
                return Err(PuenteError::NoFirmante);
            }
            indice = Some(pos);
            partes.push(
                policy::sign_part(&self.tx, i, &self.gastadas, hoja, sk)
                    .map_err(|_| PuenteError::NoFirmante)?,
            );
        }
        Ok((indice.ok_or(PuenteError::NoFirmante)?, partes))
    }

    /// Comprueba la firma de un miembro, tal como la da [`Gasto::firmar`] con la llave de `pk`:
    /// el índice es el de esa llave en cada hoja, y cada parte es su firma de esa entrada. Sirve
    /// para que quien junta firmas descarte una mala antes de armar la transacción.
    pub fn comprobar_firma(
        &self,
        pk: &hybrid::PublicKey,
        firma: &(usize, Vec<Vec<u8>>),
    ) -> Result<(), PuenteError> {
        use quantic_crypto::{mldsa, schnorr};
        let (indice, partes) = firma;
        if partes.len() != self.hojas.len() {
            return Err(PuenteError::NoFirmante);
        }
        let kh = policy_key_hash(pk);
        let prefijo = [&pk.schnorr[..], &pk.mldsa].concat();
        for (i, ((hoja, _), parte)) in self.hojas.iter().zip(partes).enumerate() {
            if hoja.keys.get(*indice) != Some(&kh) {
                return Err(PuenteError::NoFirmante);
            }
            let f = parte
                .strip_prefix(&prefijo[..])
                .filter(|f| f.len() == schnorr::SIG_LEN + mldsa::SIG_LEN)
                .ok_or(PuenteError::NoFirmante)?;
            let mut s = [0u8; schnorr::SIG_LEN];
            s.copy_from_slice(&f[..schnorr::SIG_LEN]);
            let sig = hybrid::HybridSignature {
                schnorr: s,
                mldsa: f[schnorr::SIG_LEN..].to_vec(),
            };
            let idx = u32::try_from(i).map_err(|_| PuenteError::NoFirmante)?;
            let lh = Leaf::Policy(hoja.clone()).hash();
            let msg = quantic_script::sighash::sighash(&self.tx, idx, &self.gastadas, &lh);
            hybrid::verify(pk, &msg.0, &sig).map_err(|_| PuenteError::NoFirmante)?;
        }
        Ok(())
    }

    /// Arma la transacción con las firmas `(índice, partes)`. Hacen falta `k` firmantes
    /// distintos de la hoja; con menos no hay transacción.
    pub fn completar(&self, firmas: &[(usize, Vec<Vec<u8>>)]) -> Result<Transaction, PuenteError> {
        let mut tx = self.tx.clone();
        for (i, (hoja, prueba)) in self.hojas.iter().enumerate() {
            let mut partes: Vec<(usize, Vec<u8>)> = firmas
                .iter()
                .filter(|(f, p)| *f < hoja.keys.len() && p.len() == self.hojas.len())
                .map(|(f, p)| (*f, p[i].clone()))
                .collect();
            partes.sort_by_key(|(f, _)| *f);
            partes.dedup_by_key(|(f, _)| *f);
            let pide = usize::from(hoja.k);
            if partes.len() < pide {
                return Err(PuenteError::FirmasInsuficientes {
                    tiene: partes.len(),
                    pide,
                });
            }
            tx.inputs[i].witness = policy::combine(hoja, prueba, None, &partes).ok_or(
                PuenteError::FirmasInsuficientes {
                    tiene: partes.len(),
                    pide,
                },
            )?;
        }
        Ok(tx)
    }

    /// Tarifa de la transacción: lo que gasta menos lo que paga. `None` si paga más.
    pub fn tarifa(&self) -> Option<u64> {
        let entra: u128 = self.gastadas.iter().map(|o| u128::from(o.value.0)).sum();
        let sale: u128 = self.tx.outputs.iter().map(|o| u128::from(o.value.0)).sum();
        u64::try_from(entra.checked_sub(sale)?).ok()
    }

    /// vsize con testigos del tamaño definitivo (las firmas tienen largo fijo).
    fn vsize(&self) -> u64 {
        let mut tx = self.tx.clone();
        for (i, (hoja, prueba)) in self.hojas.iter().enumerate() {
            tx.inputs[i].witness = testigo_de_relleno(hoja, prueba);
        }
        tx.vsize() as u64
    }
}

/// Testigo con firmas de relleno del mismo largo que las de verdad: sirve para medir.
fn testigo_de_relleno(hoja: &PolicyLeaf, prueba: &[Hash48]) -> Witness {
    let partes: Vec<(usize, Vec<u8>)> = (0..usize::from(hoja.k))
        .map(|i| (i, vec![0; BYTES_FIRMANTE]))
        .collect();
    policy::combine(hoja, prueba, None, &partes).unwrap_or_default()
}

/// Lo que se publica de cada lote: el lote, los depósitos que barre y la transacción.
#[derive(Clone, Debug)]
pub struct Publicacion {
    /// El lote de la L2.
    pub lote: Lote,
    /// Los depósitos que barre su transacción, en el orden de sus entradas (desde la segunda).
    pub barridos: Vec<Deposito>,
    /// La transacción de lote de la cadena base.
    pub tx: Transaction,
}

/// Un lote propuesto: lo que hay que firmar y cómo queda el puente si se publica.
#[derive(Clone, Debug)]
pub struct Propuesta {
    /// Lo que firman `k` miembros.
    pub gasto: Gasto,
    /// El lote y los depósitos barridos.
    pub lote: Lote,
    /// Los depósitos que barre.
    pub barridos: Vec<Deposito>,
    siguiente: Puente,
}

impl Propuesta {
    /// El puente tal como queda después de publicar esta propuesta.
    pub fn siguiente(&self) -> &Puente {
        &self.siguiente
    }

    /// Lo que hay que publicar, con la transacción ya firmada.
    pub fn publicacion(&self, tx: Transaction) -> Publicacion {
        Publicacion {
            lote: self.lote.clone(),
            barridos: self.barridos.clone(),
            tx,
        }
    }
}

/// Lo que la L2 sabe de los barridos, para [`Estado::aplicar`].
struct Vista<'a> {
    barridos: &'a BTreeMap<OutPoint, Barrido>,
    hechos: &'a dyn Hechos,
}

impl CadenaBase for Vista<'_> {
    fn confirmaciones_del_barrido(&self, origen: &OutPoint) -> Option<u32> {
        self.barridos
            .get(origen)
            .and_then(|b| self.hechos.confirmaciones(&b.tx))
    }
}

/// El puente: el estado de la L2, el último lote, la salida puente vigente y los depósitos
/// barridos sin acreditar. Lo lleva igual la federación y cualquier verificador.
#[derive(Clone, Debug)]
pub struct Puente {
    params: Parametros,
    red: ChainParams,
    estado: Estado,
    ultimo: Option<EncabezadoLote>,
    vigente: (OutPoint, u64),
    barridos: BTreeMap<OutPoint, Barrido>,
}

impl Puente {
    /// Puente nuevo sobre la salida `vigente` (que paga a [`Parametros::compromiso_puente`]).
    /// Todo su valor es sobrante: la L2 empieza sin deudas.
    pub fn nuevo(
        params: Parametros,
        red: ChainParams,
        vigente: (OutPoint, u64),
    ) -> Result<Self, PuenteError> {
        params.comprobar(&red)?;
        let config = Configuracion {
            federacion: params.id(),
            miembros: params.federacion.iter().map(policy_key_hash).collect(),
            k: params.k,
            cuenta_tarifas: params.cuenta_tarifas,
            confirmaciones_deposito: params.c_dep,
        };
        let estado = Estado::nuevo(config).map_err(|e| PuenteError::Parametros(e.to_string()))?;
        Ok(Self {
            params,
            red,
            estado,
            ultimo: None,
            vigente,
            barridos: BTreeMap::new(),
        })
    }

    /// Parámetros.
    pub fn params(&self) -> &Parametros {
        &self.params
    }

    /// Estado de la L2.
    pub fn estado(&self) -> &Estado {
        &self.estado
    }

    /// Encabezado del último lote.
    pub fn ultimo(&self) -> Option<&EncabezadoLote> {
        self.ultimo.as_ref()
    }

    /// Salida puente vigente y su valor.
    pub fn vigente(&self) -> (OutPoint, u64) {
        self.vigente
    }

    /// Depósitos barridos que todavía no se acreditaron.
    pub fn barridos(&self) -> impl Iterator<Item = &Barrido> {
        self.barridos.values()
    }

    /// Lo que debe la L2: saldos más depósitos barridos sin acreditar.
    pub fn deuda(&self) -> u128 {
        self.estado.total()
            + self
                .barridos
                .values()
                .map(|b| u128::from(b.deposito.valor))
                .sum::<u128>()
    }

    /// ¿Alcanza `valor` (el de la salida puente en la cadena) para todo lo que debe la L2?
    pub fn solvente_con(&self, valor: u64) -> bool {
        u128::from(valor) >= self.deuda()
    }

    /// Mínimo que cubre el costo `vbytes · tasa` con el criterio de D5 y la cota de salida.
    fn minimo(vbytes: u64, tasa: u64) -> u64 {
        vbytes
            .saturating_mul(tasa)
            .saturating_mul(100 / COSTO_MAXIMO_POR_CIEN)
            .max(MINIMO_SALIDA)
    }

    /// Comprueba que cada depósito acreditado en `txs` corresponda a un barrido de la misma
    /// cuenta y el mismo monto. Las confirmaciones las comprueba después el estado.
    fn comprobar_creditos(&self, txs: &[Firmada]) -> Result<(), PuenteError> {
        for t in txs {
            if let Tx::Deposito { a, origen, monto } = t.tx
                && let Some(b) = self.barridos.get(&origen)
                && (b.deposito.cuenta != a || b.deposito.valor != monto)
            {
                return Err(PuenteError::NoCuadra(texto(&origen)));
            }
        }
        Ok(())
    }

    /// El puente después de `lote` (ya aplicado en `estado`), si `tx` es la transacción que le
    /// corresponde: gasta la salida vigente y los barridos en orden, paga exactamente los
    /// retiros, crea la salida puente nueva, lleva la raíz y deja al puente solvente.
    fn avanzar(
        &self,
        estado: Estado,
        lote: &Lote,
        barridos: &[Deposito],
        tx: &Transaction,
        hechos: &dyn Hechos,
    ) -> Result<Self, PuenteError> {
        let mal = |m: &str| Err(PuenteError::TxNoCorresponde(m.to_string()));
        if tx.version != 2 || tx.extensions != [Extension::compromiso_l2(lote.encabezado.raiz())] {
            return mal("versión o extensión");
        }
        let entradas: Vec<OutPoint> = std::iter::once(self.vigente.0)
            .chain(barridos.iter().map(|d| d.origen))
            .collect();
        if tx.inputs.iter().map(|i| i.prevout).collect::<Vec<_>>() != entradas {
            return mal("no gasta la salida puente vigente y los barridos en orden");
        }
        let n = lote.retiros.len();
        if tx.outputs.len() != n + 1 {
            return mal("número de salidas");
        }
        for ((destino, monto), o) in lote.retiros.iter().zip(&tx.outputs) {
            if *o != TxOut::pay(Amount(*monto), *destino) {
                return mal("una salida no es el retiro que le corresponde");
            }
        }
        let nueva = &tx.outputs[n];
        if nueva.commitment != self.params.compromiso_puente() {
            return mal("la última salida no es la salida puente");
        }
        let mut siguiente_barridos = self.barridos.clone();
        let txid = ids::txid(tx);
        for d in barridos {
            if siguiente_barridos.contains_key(&d.origen) || self.estado.acreditado(&d.origen) {
                return Err(PuenteError::DepositoYaBarrido(texto(&d.origen)));
            }
            let esperada = TxOut::pay(Amount(d.valor), self.params.compromiso_deposito(&d.cuenta));
            if hechos.salida(&d.origen) != Some(esperada) {
                return Err(PuenteError::DepositoAusente(texto(&d.origen)));
            }
            siguiente_barridos.insert(
                d.origen,
                Barrido {
                    deposito: *d,
                    tx: txid,
                },
            );
        }
        // Los acreditados en este lote ya no están pendientes.
        for t in &lote.txs {
            if let Tx::Deposito { origen, .. } = t.tx {
                siguiente_barridos.remove(&origen);
            }
        }
        let entra =
            u128::from(self.vigente.1) + barridos.iter().map(|d| u128::from(d.valor)).sum::<u128>();
        let sale: u128 = tx.outputs.iter().map(|o| u128::from(o.value.0)).sum();
        if sale > entra {
            return mal("paga más de lo que gasta");
        }
        let siguiente = Self {
            params: self.params.clone(),
            red: self.red.clone(),
            estado,
            ultimo: Some(lote.encabezado.clone()),
            vigente: (
                OutPoint {
                    txid,
                    vout: u32::try_from(n).map_err(|_| PuenteError::Armado("salidas".into()))?,
                },
                nueva.value.0,
            ),
            barridos: siguiente_barridos,
        };
        if !siguiente.solvente_con(nueva.value.0) {
            return Err(PuenteError::Insolvente {
                queda: u128::from(nueva.value.0),
                debe: siguiente.deuda(),
            });
        }
        Ok(siguiente)
    }

    /// ¿Se puede barrer `d` ahora? Tiene que estar sin gastar, en un bloque, en la dirección de
    /// depósito de su cuenta y con ese valor; con margen para quedar firme antes de que venza
    /// el reembolso (§ 5.3); y con un costo de barrido de menos del 1 % (D5). No mira si ya se
    /// barrió o acreditó: eso lo hace [`Self::proponer`].
    pub fn puede_barrer(
        &self,
        d: &Deposito,
        hechos: &dyn Hechos,
        tasa: u64,
    ) -> Result<(), PuenteError> {
        self.comprobar_barrido(d, hechos, tasa).map(|_| ())
    }

    fn comprobar_barrido(
        &self,
        d: &Deposito,
        hechos: &dyn Hechos,
        tasa: u64,
    ) -> Result<(PolicyLeaf, Vec<Hash48>, TxOut), PuenteError> {
        let td = Parametros::bloques(self.params.t_d, &self.red);
        let margen = u64::from(self.params.c_dep) + u64::from(MAX_REORG) + 1;
        let compromiso = self.params.compromiso_deposito(&d.cuenta);
        let esperada = TxOut::pay(Amount(d.valor), compromiso);
        let confs = match hechos.sin_gastar(&d.origen) {
            Some((o, c)) if o == esperada => c,
            _ => return Err(PuenteError::DepositoAusente(texto(&d.origen))),
        };
        if confs == 0 {
            return Err(PuenteError::FueraDePlazo(
                texto(&d.origen),
                "todavía no está en un bloque".into(),
            ));
        }
        // § 5.3: no se empieza un barrido si faltan menos de C_dep + 21 bloques para que
        // venza el reembolso.
        if td.saturating_sub(u64::from(confs)) < margen {
            return Err(PuenteError::FueraDePlazo(
                texto(&d.origen),
                "el reembolso vence antes de que el barrido quede firme".into(),
            ));
        }
        let (hn, hr) = self.params.hojas_deposito(&d.cuenta);
        let (_, prueba, _) = policy::tree2(&hn, &hr);
        let w = testigo_de_relleno(&hn, &prueba);
        let costo = (w.encoded_len().div_ceil(4) + 60) as u64;
        let minimo = Self::minimo(costo, tasa);
        if d.valor < minimo {
            return Err(PuenteError::MontoChico {
                monto: d.valor,
                minimo,
            });
        }
        Ok((hn, prueba, esperada))
    }

    /// Propone el lote con las transacciones `txs` que además barre `barrer`, pagando `tasa`
    /// quanta por vbyte. No cambia nada: si se publica, el puente pasa a
    /// [`Propuesta::siguiente`].
    pub fn proponer(
        &self,
        txs: Vec<Firmada>,
        barrer: &[Deposito],
        hechos: &dyn Hechos,
        tasa: u64,
    ) -> Result<Propuesta, PuenteError> {
        self.comprobar_creditos(&txs)?;
        let (normal, emergencia) = self.params.hojas_puente();
        let (_, prueba_puente, _) = policy::tree2(&normal, &emergencia);
        let mut hojas = vec![(normal.clone(), prueba_puente)];
        let mut gastadas = vec![TxOut::pay(
            Amount(self.vigente.1),
            self.params.compromiso_puente(),
        )];
        // Repetidos primero: un depósito ya barrido, acreditado o dos veces en este lote.
        for (i, d) in barrer.iter().enumerate() {
            if self.barridos.contains_key(&d.origen)
                || self.estado.acreditado(&d.origen)
                || barrer[..i].iter().any(|x| x.origen == d.origen)
            {
                return Err(PuenteError::DepositoYaBarrido(texto(&d.origen)));
            }
        }
        for d in barrer {
            let (hoja, prueba, esperada) = self.comprobar_barrido(d, hechos, tasa)?;
            hojas.push((hoja, prueba));
            gastadas.push(esperada);
        }
        let mut estado = self.estado.clone();
        let vista = Vista {
            barridos: &self.barridos,
            hechos,
        };
        let lote = Lote::armar(&mut estado, self.ultimo.as_ref(), txs, &vista)?;
        for (_, monto) in &lote.retiros {
            let minimo = minimo_retiro(tasa);
            if *monto < minimo {
                return Err(PuenteError::MontoChico {
                    monto: *monto,
                    minimo,
                });
            }
        }
        let armar = |tarifa: u64| -> Result<Gasto, PuenteError> {
            let entra = u128::from(self.vigente.1)
                + barrer.iter().map(|d| u128::from(d.valor)).sum::<u128>();
            let paga =
                lote.retiros.iter().map(|r| u128::from(r.1)).sum::<u128>() + u128::from(tarifa);
            let queda = entra.checked_sub(paga).ok_or(PuenteError::Insolvente {
                queda: 0,
                debe: paga,
            })?;
            let queda = u64::try_from(queda).map_err(|_| PuenteError::Armado("monto".into()))?;
            let mut outputs: Vec<TxOut> = lote
                .retiros
                .iter()
                .map(|(d, m)| TxOut::pay(Amount(*m), *d))
                .collect();
            outputs.push(TxOut::pay(Amount(queda), self.params.compromiso_puente()));
            let inputs = std::iter::once(self.vigente.0)
                .chain(barrer.iter().map(|d| d.origen))
                .map(|prevout| TxIn {
                    prevout,
                    sequence: u32::MAX,
                    witness: Witness::default(),
                })
                .collect();
            Ok(Gasto {
                tx: Transaction {
                    version: 2,
                    inputs,
                    outputs,
                    lock_time: 0,
                    extensions: vec![Extension::compromiso_l2(lote.encabezado.raiz())],
                },
                gastadas: gastadas.clone(),
                hojas: hojas.clone(),
            })
        };
        let tarifa = armar(0)?.vsize().saturating_mul(tasa);
        let gasto = armar(tarifa)?;
        let siguiente = self.avanzar(estado, &lote, barrer, &gasto.tx, hechos)?;
        Ok(Propuesta {
            gasto,
            lote,
            barridos: barrer.to_vec(),
            siguiente,
        })
    }

    /// Lo que hace un verificador con una publicación: comprueba que la transacción tenga
    /// [`CONFIRMACIONES_MIN`] confirmaciones, que sea la que corresponde al lote, que el lote
    /// valga contra **su** vista de la cadena y que el puente quede solvente. Si todo vale,
    /// avanza; si no, no cambia nada.
    pub fn verificar(&mut self, p: &Publicacion, hechos: &dyn Hechos) -> Result<(), PuenteError> {
        let tiene = hechos.confirmaciones(&ids::txid(&p.tx));
        if tiene.is_none_or(|c| c < CONFIRMACIONES_MIN) {
            return Err(PuenteError::SinConfirmar {
                tiene,
                pide: CONFIRMACIONES_MIN,
            });
        }
        self.reaplicar(p, hechos)
    }

    /// Lo mismo que [`Self::verificar`], pero sin pedir confirmaciones a la transacción de
    /// lote: es para que la federación vuelva a cargar sus propias publicaciones (por ejemplo,
    /// al arrancar después de un corte), aunque la última todavía no esté en un bloque. Todo lo
    /// demás se comprueba igual.
    pub fn reaplicar(&mut self, p: &Publicacion, hechos: &dyn Hechos) -> Result<(), PuenteError> {
        self.comprobar_creditos(&p.lote.txs)?;
        let mut estado = self.estado.clone();
        let vista = Vista {
            barridos: &self.barridos,
            hechos,
        };
        p.lote
            .verificar(&mut estado, self.ultimo.as_ref(), &vista)?;
        *self = self.avanzar(estado, &p.lote, &p.barridos, &p.tx, hechos)?;
        Ok(())
    }

    /// Reparto de la emergencia según el último estado publicado: a cada cuenta su saldo y a
    /// cada depositante los barridos sin acreditar, en [`compromiso_de_cuenta`].
    pub fn reparto(&self) -> Vec<(Hash48, u64)> {
        let mut r: BTreeMap<Hash48, u64> = BTreeMap::new();
        for (id, c) in self.estado.cuentas() {
            *r.entry(compromiso_de_cuenta(id)).or_default() += c.saldo;
        }
        for b in self.barridos.values() {
            *r.entry(compromiso_de_cuenta(&b.deposito.cuenta))
                .or_default() += b.deposito.valor;
        }
        r.into_iter().filter(|(_, v)| *v > 0).collect()
    }

    /// Gasto de emergencia de la salida puente vigente: paga `reparto` y el resto, menos la
    /// tarifa, a `sobrante`. Lo firman `k_r` del consejo, y la cadena base solo lo acepta
    /// pasado `T_r` desde la última transacción de lote.
    pub fn emergencia(
        &self,
        reparto: &[(Hash48, u64)],
        sobrante: Hash48,
        tasa: u64,
    ) -> Result<Gasto, PuenteError> {
        let (normal, emergencia) = self.params.hojas_puente();
        let (_, _, prueba) = policy::tree2(&normal, &emergencia);
        let armar = |tarifa: u64| -> Result<Gasto, PuenteError> {
            let paga: u128 =
                reparto.iter().map(|r| u128::from(r.1)).sum::<u128>() + u128::from(tarifa);
            let resto =
                u128::from(self.vigente.1)
                    .checked_sub(paga)
                    .ok_or(PuenteError::Insolvente {
                        queda: u128::from(self.vigente.1),
                        debe: paga,
                    })?;
            let mut outputs: Vec<TxOut> = reparto
                .iter()
                .map(|(c, v)| TxOut::pay(Amount(*v), *c))
                .collect();
            let resto = u64::try_from(resto).map_err(|_| PuenteError::Armado("monto".into()))?;
            if resto >= MINIMO_SALIDA {
                outputs.push(TxOut::pay(Amount(resto), sobrante));
            }
            Ok(Gasto {
                tx: Transaction {
                    version: 1,
                    inputs: vec![TxIn {
                        prevout: self.vigente.0,
                        sequence: self.params.t_r,
                        witness: Witness::default(),
                    }],
                    outputs,
                    lock_time: 0,
                    extensions: Vec::new(),
                },
                gastadas: vec![TxOut::pay(
                    Amount(self.vigente.1),
                    self.params.compromiso_puente(),
                )],
                hojas: vec![(emergencia.clone(), prueba.clone())],
            })
        };
        let tarifa = armar(0)?.vsize().saturating_mul(tasa);
        armar(tarifa)
    }

    /// Reembolso de un depósito sin barrer: lo firma la propia cuenta y la cadena base solo lo
    /// acepta pasado `T_d`. Paga `destino` menos la tarifa.
    pub fn reembolso(
        &self,
        d: &Deposito,
        destino: Hash48,
        tasa: u64,
    ) -> Result<Gasto, PuenteError> {
        let (hn, hr) = self.params.hojas_deposito(&d.cuenta);
        let (compromiso, _, prueba) = policy::tree2(&hn, &hr);
        let armar = |tarifa: u64| Gasto {
            tx: Transaction {
                version: 1,
                inputs: vec![TxIn {
                    prevout: d.origen,
                    sequence: self.params.t_d,
                    witness: Witness::default(),
                }],
                outputs: vec![TxOut::pay(Amount(d.valor.saturating_sub(tarifa)), destino)],
                lock_time: 0,
                extensions: Vec::new(),
            },
            gastadas: vec![TxOut::pay(Amount(d.valor), compromiso)],
            hojas: vec![(hr.clone(), prueba.clone())],
        };
        let tarifa = armar(0).vsize().saturating_mul(tasa);
        Ok(armar(tarifa))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use quantic_crypto::{mldsa, schnorr};

    use super::*;

    fn llave(n: u8) -> hybrid::PublicKey {
        hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[n; 32]).unwrap(),
            mldsa: mldsa::SecretKey::from_seed(&[n; 32]),
        }
        .public()
    }

    fn decididos() -> Parametros {
        Parametros {
            federacion: (1..=15).map(llave).collect(),
            k: K_DECIDIDO,
            consejo: (101..=107).map(llave).collect(),
            k_consejo: K_CONSEJO_DECIDIDO,
            t_r: T_R_DECIDIDO,
            t_d: T_D_DECIDIDO,
            c_dep: CONFIRMACIONES_DEPOSITO,
            cuenta_tarifas: Hash48([9; 48]),
        }
    }

    fn falla(p: &Parametros, red: &ChainParams) -> bool {
        matches!(p.comprobar(red), Err(PuenteError::Parametros(_)))
    }

    #[test]
    fn plazos_decididos() {
        // 90 días y 14 días, sin pasarse de un día de margen.
        let s = |v: u32| u64::from(v & SEQUENCE_MASK) * 512;
        assert!((90 * 86_400..91 * 86_400).contains(&s(T_R_DECIDIDO)));
        assert!((14 * 86_400..15 * 86_400).contains(&s(T_D_DECIDIDO)));
        const {
            assert!(
                T_R_DECIDIDO & SEQUENCE_TYPE_FLAG != 0 && T_D_DECIDIDO & SEQUENCE_TYPE_FLAG != 0
            )
        };
    }

    #[test]
    fn por_red() {
        let p = decididos();
        p.comprobar(&ChainParams::testnet()).unwrap();
        p.comprobar(&ChainParams::regtest()).unwrap();
        assert!(falla(&p, &ChainParams::mainnet()), "nunca en mainnet");
        // En testnet, cualquier cambio a lo decidido se rechaza.
        let cambios: [fn(&mut Parametros); 7] = [
            |p| p.k = 10,
            |p| p.k_consejo = 4,
            |p| p.t_r = SEQUENCE_TYPE_FLAG | 5_000,
            |p| p.t_d = SEQUENCE_TYPE_FLAG | 3_000,
            |p| p.c_dep = 40,
            |p| {
                p.federacion.pop();
            },
            |p| {
                p.consejo.pop();
            },
        ];
        for c in cambios {
            let mut q = decididos();
            c(&mut q);
            assert!(falla(&q, &ChainParams::testnet()));
        }
    }

    #[test]
    fn reglas_que_valen_tambien_en_regtest() {
        let r = ChainParams::regtest();
        let mut p = decididos();
        p.c_dep = CONFIRMACIONES_MIN - 1;
        assert!(falla(&p, &r), "C_dep < 21");
        let mut p = decididos();
        p.consejo[3] = p.federacion[7].clone();
        assert!(falla(&p, &r), "llave compartida");
        let mut p = decididos_con_td(51);
        assert!(falla(&p, &r), "T_d sin margen");
        p.t_d = 52;
        p.comprobar(&r).unwrap();
        for malo in [0, SEQUENCE_DISABLE_FLAG | 100, 1 << 20 | 100] {
            let mut p = decididos();
            p.t_r = malo;
            assert!(falla(&p, &r), "older {malo:#x}");
        }
        let mut p = decididos();
        p.k = 16;
        assert!(falla(&p, &r), "k > n");
        let mut p = decididos();
        p.federacion[1] = p.federacion[0].clone();
        assert!(falla(&p, &r), "llave repetida");
    }

    fn decididos_con_td(td: u32) -> Parametros {
        Parametros {
            t_d: td,
            ..decididos()
        }
    }

    /// Una cadena inventada: todo depósito está sin gastar con `confs` confirmaciones.
    struct Fija {
        salida: TxOut,
        confs: u32,
    }

    impl Hechos for Fija {
        fn confirmaciones(&self, _: &Hash48) -> Option<u32> {
            None
        }
        fn sin_gastar(&self, _: &OutPoint) -> Option<(TxOut, u32)> {
            Some((self.salida.clone(), self.confs))
        }
        fn salida(&self, _: &OutPoint) -> Option<TxOut> {
            Some(self.salida.clone())
        }
    }

    #[test]
    fn un_deposito_sin_bloque_no_se_barre() {
        let p = Parametros {
            t_d: 60,
            ..decididos()
        };
        let cuenta = Hash48([1; 48]);
        let salida = TxOut::pay(Amount(10 * 100_000_000), p.compromiso_deposito(&cuenta));
        let origen = OutPoint {
            txid: Hash48([2; 48]),
            vout: 0,
        };
        let vigente = OutPoint {
            txid: Hash48([3; 48]),
            vout: 0,
        };
        let puente = Puente::nuevo(p, ChainParams::regtest(), (vigente, 100_000_000)).unwrap();
        let d = Deposito {
            origen,
            valor: salida.value.0,
            cuenta,
        };
        let sin_bloque = Fija {
            salida: salida.clone(),
            confs: 0,
        };
        assert!(matches!(
            puente.proponer(vec![], &[d], &sin_bloque, 1),
            Err(PuenteError::FueraDePlazo(..))
        ));
        let en_bloque = Fija { salida, confs: 1 };
        puente.proponer(vec![], &[d], &en_bloque, 1).unwrap();
    }

    /// El mismo lote con otra tasa tiene la misma huella y otra tarifa; cualquier otro cambio
    /// da otra huella. La tarifa sale del sobrante: con una tasa que no alcanza, no hay lote.
    #[test]
    fn huella_del_mismo_lote_con_otra_tarifa() {
        let p = Parametros {
            t_d: 60,
            ..decididos()
        };
        let cuenta = Hash48([1; 48]);
        let salida = TxOut::pay(Amount(10 * 100_000_000), p.compromiso_deposito(&cuenta));
        let valor = salida.value.0;
        let d = |b: u8| Deposito {
            origen: OutPoint {
                txid: Hash48([b; 48]),
                vout: 0,
            },
            valor,
            cuenta,
        };
        let vigente = OutPoint {
            txid: Hash48([3; 48]),
            vout: 0,
        };
        let puente = Puente::nuevo(p, ChainParams::regtest(), (vigente, 100_000_000)).unwrap();
        let h = Fija { salida, confs: 1 };
        let a = puente.proponer(vec![], &[d(2)], &h, 1).unwrap();
        let b = puente.proponer(vec![], &[d(2)], &h, 3).unwrap();
        let ha = huella_lote(0, &a.gasto.tx).unwrap();
        assert_eq!(ha, huella_lote(0, &b.gasto.tx).unwrap());
        assert_ne!(a.gasto.tx, b.gasto.tx);
        let (ta, tb) = (a.gasto.tarifa().unwrap(), b.gasto.tarifa().unwrap());
        assert_eq!(tb, 3 * ta);
        // Solo cambia el cambio del puente, y en lo mismo que la tarifa.
        let ultimo = |g: &Gasto| g.tx.outputs.last().unwrap().value.0;
        assert_eq!(ultimo(&a.gasto) - ultimo(&b.gasto), tb - ta);
        assert_eq!(a.lote.encabezado, b.lote.encabezado);
        // Otro número, otro depósito barrido: otra huella.
        assert_ne!(ha, huella_lote(1, &a.gasto.tx).unwrap());
        let c = puente.proponer(vec![], &[d(4)], &h, 1).unwrap();
        assert_ne!(ha, huella_lote(0, &c.gasto.tx).unwrap());
        // Cualquier otro campo de la transacción cambia la huella.
        let cambios: [fn(&mut Transaction); 6] = [
            |t| t.inputs[0].prevout.vout = 1,
            |t| t.inputs[0].sequence = 0,
            |t| {
                t.outputs
                    .insert(0, TxOut::pay(Amount(1_000), Hash48([7; 48])))
            },
            |t| t.outputs.last_mut().unwrap().commitment = Hash48([8; 48]),
            |t| t.extensions[0].data[0] ^= 1,
            |t| t.lock_time = 1,
        ];
        for (i, c) in cambios.iter().enumerate() {
            let mut t = a.gasto.tx.clone();
            c(&mut t);
            assert_ne!(ha, huella_lote(0, &t).unwrap(), "cambio {i}");
        }
        // Los testigos no cuentan.
        let mut t = a.gasto.tx.clone();
        t.inputs[0].witness = Witness(vec![vec![1, 2, 3]]);
        assert_eq!(ha, huella_lote(0, &t).unwrap());
        // Con una tasa enorme no hay lote: aquí el depósito queda por debajo del mínimo de D5
        // antes de que la tarifa pase del sobrante. Es el caso en que la propuesta deja de valer
        // por otra causa, y el coordinador no la reemplaza.
        let r = puente.proponer(vec![], &[d(2)], &h, 1_000_000);
        assert!(
            matches!(r, Err(PuenteError::MontoChico { .. })),
            "{:?}",
            r.err()
        );
        assert!(
            huella_lote(
                0,
                &Transaction {
                    outputs: vec![],
                    ..a.gasto.tx.clone()
                }
            )
            .is_none()
        );
    }

    #[test]
    fn comprobar_firma_acepta_la_de_cada_miembro_y_rechaza_las_malas() {
        let sk = |n: u8| hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[n; 32]).unwrap(),
            mldsa: mldsa::SecretKey::from_seed(&[n; 32]),
        };
        let p = Parametros {
            t_d: 60,
            ..decididos()
        };
        let cuenta = Hash48([1; 48]);
        let salida = TxOut::pay(Amount(10 * 100_000_000), p.compromiso_deposito(&cuenta));
        let vigente = OutPoint {
            txid: Hash48([3; 48]),
            vout: 0,
        };
        let puente = Puente::nuevo(p, ChainParams::regtest(), (vigente, 100_000_000)).unwrap();
        let d = Deposito {
            origen: OutPoint {
                txid: Hash48([2; 48]),
                vout: 0,
            },
            valor: salida.value.0,
            cuenta,
        };
        // Dos entradas (puente y depósito): dos hojas, dos partes por firma.
        let prop = puente
            .proponer(vec![], &[d], &Fija { salida, confs: 1 }, 1)
            .unwrap();
        let g = &prop.gasto;
        let f3 = g.firmar(&sk(3)).unwrap();
        assert_eq!(f3.1.len(), 2);
        g.comprobar_firma(&llave(3), &f3).unwrap();
        // Con la llave de otro miembro, con otro índice, una parte cambiada o de menos: no.
        assert!(g.comprobar_firma(&llave(4), &f3).is_err());
        assert!(
            g.comprobar_firma(&llave(3), &(f3.0 + 1, f3.1.clone()))
                .is_err()
        );
        let mut mala = f3.clone();
        let ultimo = mala.1[1].len() - 1;
        mala.1[1][ultimo] ^= 1;
        assert!(g.comprobar_firma(&llave(3), &mala).is_err());
        assert!(
            g.comprobar_firma(&llave(3), &(f3.0, vec![f3.1[0].clone()]))
                .is_err()
        );
        // La firma de otro gasto no vale para este.
        let otra = puente
            .proponer(
                vec![],
                &[],
                &Fija {
                    salida: TxOut::pay(Amount(1), Hash48([0; 48])),
                    confs: 1,
                },
                1,
            )
            .unwrap();
        let f3_otra = otra.gasto.firmar(&sk(3)).unwrap();
        assert!(
            g.comprobar_firma(
                &llave(3),
                &(f3_otra.0, vec![f3_otra.1[0].clone(), f3.1[1].clone()])
            )
            .is_err()
        );
        // Y un no miembro no tiene firma.
        assert!(g.firmar(&sk(200)).is_err());
    }

    #[test]
    fn direcciones_distintas_y_sin_reembolso_en_el_puente() {
        let p = decididos();
        let (a, b) = (Hash48([1; 48]), Hash48([2; 48]));
        assert_ne!(p.compromiso_deposito(&a), p.compromiso_deposito(&b));
        assert_ne!(p.compromiso_deposito(&a), p.compromiso_puente());
        let (normal, emergencia) = p.hojas_puente();
        assert_eq!(normal.k, 11);
        assert_eq!(normal.keys.len(), 15);
        assert_eq!((emergencia.k, emergencia.keys.len()), (5, 7));
        assert_eq!(emergencia.older, Some(T_R_DECIDIDO));
        // Ninguna hoja del puente es de un usuario.
        assert!(!normal.keys.contains(&a) && !emergencia.keys.contains(&a));
        let (n2, reembolso) = p.hojas_deposito(&a);
        assert_eq!(n2, normal);
        assert_eq!((reembolso.k, reembolso.keys.clone()), (1, vec![a]));
        assert_eq!(reembolso.older, Some(T_D_DECIDIDO));
    }

    // --- Huecos que encontró cargo-mutants (docs/pruebas-mutacion.md) ---

    const QTIC: u64 = 100_000_000;

    fn sk(n: u8) -> hybrid::SecretKey {
        hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[n; 32]).unwrap(),
            mldsa: mldsa::SecretKey::from_seed(&[n; 32]),
        }
    }

    /// Una cadena inventada en la que, además, el barrido tiene `conf_tx` confirmaciones.
    struct Cadena {
        salida: TxOut,
        confs: u32,
        conf_tx: Option<u32>,
    }

    impl Hechos for Cadena {
        fn confirmaciones(&self, _: &Hash48) -> Option<u32> {
            self.conf_tx
        }
        fn sin_gastar(&self, _: &OutPoint) -> Option<(TxOut, u32)> {
            Some((self.salida.clone(), self.confs))
        }
        fn salida(&self, _: &OutPoint) -> Option<TxOut> {
            Some(self.salida.clone())
        }
    }

    const VIGENTE: u64 = 100 * QTIC;

    fn vigente() -> OutPoint {
        OutPoint {
            txid: Hash48([3; 48]),
            vout: 0,
        }
    }

    fn origen() -> OutPoint {
        OutPoint {
            txid: Hash48([2; 48]),
            vout: 0,
        }
    }

    fn regtest_td60() -> Parametros {
        Parametros {
            t_d: 60,
            ..decididos()
        }
    }

    /// Un puente regtest y un depósito de `valor` para la cuenta de `llave(201)`, sin barrer.
    fn con_deposito(valor: u64) -> (Puente, Deposito, Cadena) {
        let p = regtest_td60();
        let cuenta = crate::tx::id_de(&llave(201));
        let salida = TxOut::pay(Amount(valor), p.compromiso_deposito(&cuenta));
        let puente = Puente::nuevo(p, ChainParams::regtest(), (vigente(), VIGENTE)).unwrap();
        let d = Deposito {
            origen: origen(),
            valor,
            cuenta,
        };
        let h = Cadena {
            salida,
            confs: 1,
            conf_tx: Some(30),
        };
        (puente, d, h)
    }

    /// El mismo, con el depósito ya barrido y acreditado.
    fn con_saldo(valor: u64) -> (Puente, Deposito, Cadena) {
        let (puente, d, h) = con_deposito(valor);
        let barrido = puente.proponer(vec![], &[d], &h, 1).unwrap();
        let credito = Firmada {
            tx: Tx::Deposito {
                a: d.cuenta,
                origen: d.origen,
                monto: valor,
            },
            firma: None,
        };
        let acreditado = barrido
            .siguiente()
            .proponer(vec![credito], &[], &h, 1)
            .unwrap();
        (acreditado.siguiente().clone(), d, h)
    }

    #[test]
    fn el_margen_de_td_se_cumple_justo() {
        // Con T_d = 60 y C_dep = 30 hace falta T_d − confirmaciones ≥ 30 + 20 + 1.
        let (puente, d, h) = con_deposito(10 * QTIC);
        let margen = 30 + MAX_REORG + 1;
        let con = |confs: u32| Fija {
            salida: h.salida.clone(),
            confs,
        };
        puente.puede_barrer(&d, &con(60 - margen), 1).unwrap();
        for confs in [60 - margen + 1, 0] {
            assert!(matches!(
                puente.puede_barrer(&d, &con(confs), 1),
                Err(PuenteError::FueraDePlazo(..))
            ));
        }
        // Una salida que no es la del depósito: ausente.
        let otra = Fija {
            salida: TxOut::pay(Amount(d.valor - 1), h.salida.commitment),
            confs: 1,
        };
        assert!(matches!(
            puente.puede_barrer(&d, &otra, 1),
            Err(PuenteError::DepositoAusente(..))
        ));
    }

    #[test]
    fn deposito_justo_en_el_minimo_y_uno_menos() {
        let p = regtest_td60();
        let cuenta = crate::tx::id_de(&llave(201));
        let (hn, hr) = p.hojas_deposito(&cuenta);
        let (_, prueba, _) = policy::tree2(&hn, &hr);
        let costo = (testigo_de_relleno(&hn, &prueba).encoded_len().div_ceil(4) + 60) as u64;
        let tasa = 3;
        let minimo = (costo * tasa * 100).max(MINIMO_SALIDA);
        let puente =
            Puente::nuevo(p.clone(), ChainParams::regtest(), (vigente(), VIGENTE)).unwrap();
        for (valor, vale) in [(minimo, true), (minimo - 1, false)] {
            let d = Deposito {
                origen: origen(),
                valor,
                cuenta,
            };
            let salida = TxOut::pay(Amount(valor), p.compromiso_deposito(&cuenta));
            let r = puente.puede_barrer(&d, &Fija { salida, confs: 1 }, tasa);
            if vale {
                r.unwrap();
            } else {
                assert!(matches!(r, Err(PuenteError::MontoChico { .. })), "{r:?}");
            }
        }
    }

    #[test]
    fn retiro_justo_en_el_minimo_y_uno_menos() {
        let (puente, d, h) = con_saldo(10 * QTIC);
        assert_eq!(puente.estado().cuenta(&d.cuenta).saldo, 10 * QTIC);
        let fed = puente.params().id();
        let bytes = TxOut::pay(Amount(0), Hash48([0; 48])).to_bytes().len() as u64;
        let min = minimo_retiro(1);
        assert_eq!(min, (bytes * 100).max(MINIMO_SALIDA));
        assert_eq!(minimo_retiro(50), bytes * 50 * 100);
        let retiro = |monto| {
            Firmada::firmar(
                Tx::Retiro {
                    de: d.cuenta,
                    destino: Hash48([5; 48]),
                    monto,
                    tarifa: 1_000,
                    nonce: 0,
                },
                &sk(201),
                &fed,
            )
            .unwrap()
        };
        assert!(matches!(
            puente.proponer(vec![retiro(min - 1)], &[], &h, 1),
            Err(PuenteError::MontoChico { .. })
        ));
        let p = puente.proponer(vec![retiro(min)], &[], &h, 1).unwrap();
        assert_eq!(p.lote.retiros, vec![(Hash48([5; 48]), min)]);
    }

    #[test]
    fn el_reparto_de_emergencia_deja_fuera_las_cuentas_sin_saldo_y_paga_el_sobrante() {
        let (puente, d, h) = con_saldo(10 * QTIC);
        let suya = compromiso_de_cuenta(&d.cuenta);
        assert_eq!(puente.reparto(), vec![(suya, 10 * QTIC)]);
        // Retira todo: su cuenta queda con nonce y sin saldo, y no entra en el reparto.
        let fed = puente.params().id();
        let todo = Firmada::firmar(
            Tx::Retiro {
                de: d.cuenta,
                destino: Hash48([5; 48]),
                monto: 10 * QTIC - 1_000,
                tarifa: 1_000,
                nonce: 0,
            },
            &sk(201),
            &fed,
        )
        .unwrap();
        let vacio = puente.proponer(vec![todo], &[], &h, 1).unwrap();
        let despues = vacio.siguiente();
        assert_eq!(despues.estado().cuenta(&d.cuenta).saldo, 0);
        let tarifas = compromiso_de_cuenta(&despues.params().cuenta_tarifas);
        assert_eq!(despues.reparto(), vec![(tarifas, 1_000)]);
        // La emergencia paga el reparto y devuelve el resto, menos la tarifa, al sobrante.
        let reparto = puente.reparto();
        let g = puente.emergencia(&reparto, Hash48([6; 48]), 1).unwrap();
        assert_eq!(g.tx.outputs.len(), reparto.len() + 1);
        assert_eq!(g.tx.outputs[0], TxOut::pay(Amount(10 * QTIC), suya));
        let sobrante = &g.tx.outputs[reparto.len()];
        assert_eq!(sobrante.commitment, Hash48([6; 48]));
        assert!(sobrante.value.0 >= MINIMO_SALIDA);
    }

    #[test]
    fn completar_con_firmas_de_mas_de_menos_o_mal_formadas_y_la_tarifa_estimada() {
        let (puente, d, h) = con_deposito(10 * QTIC);
        let prop = puente.proponer(vec![], &[d], &h, 1).unwrap();
        let g = &prop.gasto;
        let firmas: Vec<_> = (1..=13).map(|n| g.firmar(&sk(n)).unwrap()).collect();
        // Con 13 se usan 11, y la transacción mide lo que se estimó para la tarifa.
        let tx = g.completar(&firmas).unwrap();
        assert_eq!(tx.vsize() as u64, g.vsize());
        assert_eq!(
            g.completar(&firmas[..11]).unwrap().vsize() as u64,
            g.vsize()
        );
        let insuficientes = |f: &[(usize, Vec<Vec<u8>>)]| {
            matches!(
                g.completar(f),
                Err(PuenteError::FirmasInsuficientes {
                    tiene: 10,
                    pide: 11
                })
            )
        };
        assert!(insuficientes(&firmas[..10]));
        // Una repetida no cuenta dos veces; una con partes de menos o con un índice fuera de
        // la hoja, tampoco.
        let con = |extra: (usize, Vec<Vec<u8>>)| {
            let mut f = firmas[..10].to_vec();
            f.push(extra);
            f
        };
        assert!(insuficientes(&con(firmas[0].clone())));
        assert!(insuficientes(&con((
            firmas[10].0,
            vec![firmas[10].1[0].clone()]
        ))));
        assert!(insuficientes(&con((15, firmas[10].1.clone()))));
    }

    #[test]
    fn un_verificador_rechaza_una_transaccion_sin_la_raiz_de_otra_version_o_que_paga_de_mas() {
        let (puente, d, h) = con_deposito(10 * QTIC);
        let prop = puente.proponer(vec![], &[d], &h, 1).unwrap();
        let bien = prop.publicacion(prop.gasto.tx.clone());
        puente.clone().reaplicar(&bien, &h).unwrap();
        let mut sin_raiz = bien.clone();
        sin_raiz.tx.extensions.clear();
        let mut otra_raiz = bien.clone();
        otra_raiz.tx.extensions = vec![Extension::compromiso_l2([8; 32])];
        let mut version = bien.clone();
        version.tx.version = 1;
        let mut de_mas = bien.clone();
        let n = de_mas.tx.outputs.len() - 1;
        de_mas.tx.outputs[n].value = Amount(VIGENTE + d.valor + 1);
        for (mala, dice) in [
            (sin_raiz, "versión o extensión"),
            (otra_raiz, "versión o extensión"),
            (version, "versión o extensión"),
            (de_mas, "paga más de lo que gasta"),
        ] {
            let r = puente.clone().reaplicar(&mala, &h);
            assert!(
                matches!(&r, Err(PuenteError::TxNoCorresponde(m)) if m == dice),
                "{dice}: {r:?}"
            );
        }
    }

    #[test]
    fn un_verificador_no_acepta_barrer_dos_veces_el_mismo_deposito() {
        let (puente, d, h) = con_deposito(10 * QTIC);
        assert!(puente.ultimo().is_none());
        let barrido = puente.proponer(vec![], &[d], &h, 1).unwrap();
        let pendiente = barrido.siguiente().clone();
        assert_eq!(pendiente.ultimo().unwrap().numero, 0);
        assert_eq!(
            pendiente.barridos().map(|b| b.deposito).collect::<Vec<_>>(),
            vec![d]
        );
        let credito = Firmada {
            tx: Tx::Deposito {
                a: d.cuenta,
                origen: d.origen,
                monto: d.valor,
            },
            firma: None,
        };
        let acreditado = pendiente.proponer(vec![credito], &[], &h, 1).unwrap();
        let despues = acreditado.siguiente().clone();
        assert_eq!(despues.ultimo().unwrap().numero, 1);
        assert_eq!(despues.barridos().count(), 0);
        // Una publicación que, además, vuelve a barrer el depósito: pendiente (lote 1) o ya
        // acreditado (lote 2).
        let otra = |puente: &Puente, txs: Vec<Firmada>| {
            let prop = puente.proponer(txs, &[], &h, 1).unwrap();
            let mut p = prop.publicacion(prop.gasto.tx.clone());
            p.barridos.push(d);
            p.tx.inputs.push(TxIn {
                prevout: d.origen,
                sequence: 0,
                witness: Witness::default(),
            });
            p
        };
        let fed = puente.params().id();
        let pago = Firmada::firmar(
            Tx::Transferencia {
                de: d.cuenta,
                a: Hash48([4; 48]),
                monto: QTIC,
                tarifa: 1_000,
                nonce: 0,
            },
            &sk(201),
            &fed,
        )
        .unwrap();
        for (base, mala) in [
            (
                &pendiente,
                otra(&pendiente, vec![acreditado.lote.txs[0].clone()]),
            ),
            (&despues, otra(&despues, vec![pago])),
        ] {
            let r = base.clone().reaplicar(&mala, &h);
            assert!(matches!(r, Err(PuenteError::DepositoYaBarrido(_))), "{r:?}");
        }
    }

    #[test]
    fn c_dep_minimo_y_plazos_por_tiempo_en_bloques() {
        let red = ChainParams::regtest();
        assert!(!falla(
            &Parametros {
                c_dep: CONFIRMACIONES_MIN,
                ..regtest_td60()
            },
            &red
        ));
        assert!(falla(
            &Parametros {
                c_dep: CONFIRMACIONES_MIN - 1,
                ..regtest_td60()
            },
            &red
        ));
        let testnet = ChainParams::testnet();
        assert_eq!(
            Parametros::bloques(T_D_DECIDIDO, &testnet),
            2_363 * 512 / testnet.target_spacing
        );
        assert_eq!(Parametros::bloques(60, &testnet), 60);
    }
}
