//! Estado de la L2: cuentas, depósitos acreditados y configuración, con su raíz.
use std::collections::{BTreeMap, BTreeSet};

use quantic_crypto::hash::tagged;
use quantic_primitives::{Amount, Hash48, OutPoint};
use thiserror::Error;

use crate::{
    etiquetas::{CONFIG, CUENTA, DEPOSITO},
    merkle,
    tx::{Firmada, Tx, TxError},
};

/// Reorganización más profunda que acepta un nodo (`max_reorg_depth` de los parámetros de
/// consenso, igual en las tres redes). Una prueba comprueba que no se desfasa.
pub const MAX_REORG: u32 = 20;

/// Confirmaciones mínimas del barrido de un depósito antes de acreditarlo: una más que la
/// reorganización máxima, así deshacer el barrido exigiría una reorganización que ningún nodo
/// acepta (`docs/l2/federada.md` § 5.3).
pub const CONFIRMACIONES_MIN: u32 = MAX_REORG + 1;

/// Confirmaciones de depósito decididas (D4): el mínimo más un margen. Es la que usan las
/// pruebas; una configuración puede pedir más, nunca menos de [`CONFIRMACIONES_MIN`].
pub const CONFIRMACIONES_DEPOSITO: u32 = 30;

/// Lo que la L2 necesita saber de la cadena base. Sin puente, en las pruebas es una tabla.
pub trait CadenaBase {
    /// Confirmaciones de la transacción de lote que gastó (barrió) `origen` hacia el puente, si
    /// lo hay. `None` si `origen` sigue sin gastar o lo gastó otra transacción.
    fn confirmaciones_del_barrido(&self, origen: &OutPoint) -> Option<u32>;
}

/// Configuración que no se acepta.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    /// Menos confirmaciones que [`CONFIRMACIONES_MIN`].
    #[error("confirmaciones de depósito {0}: el mínimo es {CONFIRMACIONES_MIN}")]
    Confirmaciones(u32),
    /// `k` fuera de `1..=n`, o `n` mayor que 16 (el tope de la hoja 0x03).
    #[error("umbral {k}-de-{n} inválido")]
    Umbral {
        /// Firmas pedidas.
        k: u8,
        /// Miembros.
        n: usize,
    },
}

/// Saldo y nonce de una cuenta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cuenta {
    /// Quanta.
    pub saldo: u64,
    /// Transacciones firmadas ya aplicadas.
    pub nonce: u64,
}

/// Configuración de la federación (hoja de configuración del estado).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuracion {
    /// Id de la federación; va en cada firma.
    pub federacion: Hash48,
    /// `key_hash` de sus miembros.
    pub miembros: Vec<Hash48>,
    /// Firmas que hacen falta.
    pub k: u8,
    /// Cuenta que cobra las tarifas.
    pub cuenta_tarifas: Hash48,
    /// Confirmaciones que tiene que tener el barrido de un depósito para acreditarlo; al menos
    /// [`CONFIRMACIONES_MIN`]. Lo decidido es [`CONFIRMACIONES_DEPOSITO`].
    pub confirmaciones_deposito: u32,
}

impl Configuracion {
    fn hoja(&self) -> Hash48 {
        let mut b = Vec::with_capacity(48 * (self.miembros.len() + 2) + 2);
        b.extend_from_slice(&self.federacion.0);
        b.push(self.k);
        b.push(u8::try_from(self.miembros.len()).unwrap_or(u8::MAX));
        for m in &self.miembros {
            b.extend_from_slice(&m.0);
        }
        b.extend_from_slice(&self.cuenta_tarifas.0);
        b.extend_from_slice(&self.confirmaciones_deposito.to_le_bytes());
        tagged(CONFIG, &[&b])
    }
}

/// Estado completo, en memoria.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Estado {
    config: Configuracion,
    cuentas: BTreeMap<Hash48, Cuenta>,
    depositos: BTreeSet<(Hash48, u32)>,
}

/// Suma con el tope de monedas de la cadena base.
fn suma(a: u64, b: u64) -> Result<u64, TxError> {
    Amount(a)
        .checked_add(Amount(b))
        .map(|x| x.0)
        .ok_or(TxError::Fondos)
}

impl Estado {
    /// Estado inicial, sin cuentas. Rechaza una configuración con menos confirmaciones de
    /// depósito que [`CONFIRMACIONES_MIN`] o con un umbral imposible.
    pub fn nuevo(config: Configuracion) -> Result<Self, ConfigError> {
        if config.confirmaciones_deposito < CONFIRMACIONES_MIN {
            return Err(ConfigError::Confirmaciones(config.confirmaciones_deposito));
        }
        let n = config.miembros.len();
        if config.k == 0 || usize::from(config.k) > n || n > 16 {
            return Err(ConfigError::Umbral { k: config.k, n });
        }
        Ok(Self {
            config,
            cuentas: BTreeMap::new(),
            depositos: BTreeSet::new(),
        })
    }

    /// Configuración vigente.
    pub fn config(&self) -> &Configuracion {
        &self.config
    }

    /// Cuenta (vacía si no existe).
    pub fn cuenta(&self, id: &Hash48) -> Cuenta {
        self.cuentas.get(id).copied().unwrap_or_default()
    }

    /// Suma de todos los saldos.
    pub fn total(&self) -> u128 {
        self.cuentas.values().map(|c| u128::from(c.saldo)).sum()
    }

    /// Cuentas con saldo o nonce, ordenadas por id.
    pub fn cuentas(&self) -> impl Iterator<Item = (&Hash48, &Cuenta)> {
        self.cuentas.iter()
    }

    /// ¿Ya se acreditó el depósito `o`?
    pub fn acreditado(&self, o: &OutPoint) -> bool {
        self.depositos.contains(&(o.txid, o.vout))
    }

    /// Raíz del estado: configuración, cuentas por id y depósitos por outpoint. Las cuentas
    /// vacías no están.
    pub fn raiz(&self) -> Hash48 {
        let mut hojas = vec![self.config.hoja()];
        hojas.extend(self.cuentas.iter().map(|(id, c)| {
            tagged(
                CUENTA,
                &[&id.0, &c.saldo.to_le_bytes(), &c.nonce.to_le_bytes()],
            )
        }));
        hojas.extend(
            self.depositos
                .iter()
                .map(|(t, v)| tagged(DEPOSITO, &[&t.0, &v.to_le_bytes()])),
        );
        merkle::raiz(&hojas)
    }

    fn pone(&mut self, id: Hash48, c: Cuenta) {
        if c == Cuenta::default() {
            self.cuentas.remove(&id);
        } else {
            self.cuentas.insert(id, c);
        }
    }

    /// Aplica una transacción. Si no vale, devuelve el motivo y **no cambia nada**. Un retiro
    /// devuelve `(destino, monto)`: lo que la transacción de lote tiene que pagar.
    ///
    /// Un depósito solo vale si `cadena` dice que su barrido tiene las confirmaciones de la
    /// configuración.
    pub fn aplicar(
        &mut self,
        f: &Firmada,
        cadena: &dyn CadenaBase,
    ) -> Result<Option<(Hash48, u64)>, TxError> {
        f.comprobar_firma(&self.config.federacion)?;
        match f.tx {
            Tx::Deposito { a, origen, monto } => {
                let OutPoint { txid, vout } = origen;
                if monto == 0 {
                    return Err(TxError::MontoCero);
                }
                if self.depositos.contains(&(txid, vout)) {
                    return Err(TxError::DepositoRepetido);
                }
                let necesita = self.config.confirmaciones_deposito;
                let tiene = cadena.confirmaciones_del_barrido(&origen);
                if tiene.is_none_or(|c| c < necesita) {
                    return Err(TxError::DepositoSinFirmeza { tiene, necesita });
                }
                let mut c = self.cuenta(&a);
                c.saldo = suma(c.saldo, monto)?;
                self.pone(a, c);
                self.depositos.insert((txid, vout));
                Ok(None)
            }
            Tx::Transferencia {
                de,
                a: destino,
                monto,
                tarifa,
                nonce,
            }
            | Tx::Retiro {
                de,
                destino,
                monto,
                tarifa,
                nonce,
            } => {
                let origen = self.cuenta(&de);
                if nonce != origen.nonce {
                    return Err(TxError::Nonce {
                        dado: nonce,
                        esperado: origen.nonce,
                    });
                }
                if monto == 0 {
                    return Err(TxError::MontoCero);
                }
                let gasto = suma(monto, tarifa)?;
                let saldo = origen.saldo.checked_sub(gasto).ok_or(TxError::Fondos)?;
                let nonce = origen.nonce.checked_add(1).ok_or(TxError::Fondos)?;
                let es_retiro = matches!(f.tx, Tx::Retiro { .. });
                let tarifas = self.config.cuenta_tarifas;
                // Todo se calcula antes de escribir: si algo desborda, el estado queda igual.
                let mut nuevo = self.clone();
                nuevo.pone(de, Cuenta { saldo, nonce });
                if !es_retiro {
                    let mut c = nuevo.cuenta(&destino);
                    c.saldo = suma(c.saldo, monto)?;
                    nuevo.pone(destino, c);
                }
                let mut c = nuevo.cuenta(&tarifas);
                c.saldo = suma(c.saldo, tarifa)?;
                nuevo.pone(tarifas, c);
                *self = nuevo;
                Ok(es_retiro.then_some((destino, monto)))
            }
        }
    }
}
