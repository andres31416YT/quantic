//! El puente de la L2 contra `quanticd` regtest efímeros: solo 127.0.0.1, carpetas temporales,
//! todo se apaga al terminar. Llaves y datos PRUEBA-NO-USAR.
//!
//! Federación 11-de-15 y consejo 5-de-7 como lo decidido, `C_dep` = 30. `T_r` y `T_d` van en
//! bloques (40 y 60) para poder llegar a ellos en una prueba; en testnet el puente solo acepta los
//! 90 y 14 días decididos.
//!
//! Necesita `quanticd` ya compilado (`cargo test --workspace` lo hace; si no,
//! `cargo build -p quantic-node`). Sin él falla: no se salta.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::path::{Path, PathBuf};

use quantic_cli::{
    cartera::{self, Cartera},
    rpc::Rpc,
};
use quantic_consensus::ChainParams;
use quantic_crypto::{hybrid, ids, mldsa, schnorr};
use quantic_l2_federada::{
    LoteError, TxError,
    puente::{Deposito, Gasto, Hechos, Parametros, Puente, PuenteError, compromiso_de_cuenta},
    tx::{Firmada, Tx, id_de},
};
use quantic_primitives::{
    Amount, Decodable, Encodable, Hash48, OutPoint, Transaction, TxOut, Witness,
};
use quantic_testkit::red::{Nodo, Red, puerto_libre};
use quantic_wallet::address;
use serde_json::{Value, json};

/// Frase de PRUEBA (vector público de BIP-39): nunca con fondos reales.
const FRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                     zoo zoo zoo zoo vote";
const QTIC: u64 = 100_000_000;
/// `T_r` y `T_d` de regtest, en bloques.
const T_R: u32 = 40;
const T_D: u32 = 60;
/// Llaves de PRUEBA: federación 1..=15, consejo 101..=107, usuarios 201.., tarifas 250.
const FEDERACION: std::ops::RangeInclusive<u8> = 1..=15;
const CONSEJO: std::ops::RangeInclusive<u8> = 101..=107;

fn llave(n: u8) -> hybrid::SecretKey {
    hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[n; 32]).unwrap(),
        mldsa: mldsa::SecretKey::from_seed(&[n; 32]),
    }
}

fn id(n: u8) -> Hash48 {
    id_de(&llave(n).public())
}

fn params() -> Parametros {
    Parametros {
        federacion: FEDERACION.map(|n| llave(n).public()).collect(),
        k: 11,
        consejo: CONSEJO.map(|n| llave(n).public()).collect(),
        k_consejo: 5,
        t_r: T_R,
        t_d: T_D,
        c_dep: 30,
        cuenta_tarifas: id(250),
    }
}

fn firmar(g: &Gasto, llaves: impl IntoIterator<Item = u8>) -> Result<Transaction, PuenteError> {
    let f: Vec<_> = llaves
        .into_iter()
        .map(|n| g.firmar(&llave(n)).unwrap())
        .collect();
    g.completar(&f)
}

/// Firma de la federación (los 11 primeros).
fn federacion(g: &Gasto) -> Transaction {
    firmar(g, 1..=11).unwrap()
}

fn pago(de: u8, a: u8, monto: u64, nonce: u64, fed: &Hash48) -> Firmada {
    let tx = Tx::Transferencia {
        de: id(de),
        a: id(a),
        monto,
        tarifa: 1_000,
        nonce,
    };
    Firmada::firmar(tx, &llave(de), fed).unwrap()
}

fn retiro(de: u8, destino: Hash48, monto: u64, nonce: u64, fed: &Hash48) -> Firmada {
    let tx = Tx::Retiro {
        de: id(de),
        destino,
        monto,
        tarifa: 1_000,
        nonce,
    };
    Firmada::firmar(tx, &llave(de), fed).unwrap()
}

fn credito(d: &Deposito) -> Firmada {
    Firmada {
        tx: Tx::Deposito {
            a: d.cuenta,
            origen: d.origen,
            monto: d.valor,
        },
        firma: None,
    }
}

/// Carpeta de una prueba; se borra al terminar.
struct Carpeta(PathBuf);

impl Carpeta {
    fn new(nombre: &str) -> Self {
        let d = std::env::temp_dir().join(format!("puente-l2-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl Drop for Carpeta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn quanticd() -> PathBuf {
    // target/<perfil>/deps/puente_regtest-… → target/<perfil>/quanticd
    let exe = std::env::current_exe().unwrap();
    let q = exe.parent().unwrap().parent().unwrap().join("quanticd");
    assert!(
        q.exists(),
        "falta {}: cargo build -p quantic-node",
        q.display()
    );
    q
}

fn bloquear<F: Future>(f: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

fn hx(h: &Hash48) -> Value {
    json!(hex::encode(h.0))
}

/// La cadena según un nodo, por RPC.
struct PorRpc<'a>(&'a Rpc);

impl Hechos for PorRpc<'_> {
    fn confirmaciones(&self, txid: &Hash48) -> Option<u32> {
        let v = bloquear(
            self.0
                .call("getrawtransaction", vec![hx(txid), json!(true)]),
        )
        .ok()?;
        v["confirmations"]
            .as_u64()
            .filter(|c| *c > 0)
            .and_then(|c| u32::try_from(c).ok())
    }

    fn sin_gastar(&self, o: &OutPoint) -> Option<(TxOut, u32)> {
        let v = bloquear(self.0.call("gettxout", vec![hx(&o.txid), json!(o.vout)])).ok()?;
        let c = Hash48::from_slice(&hex::decode(v["commitment"].as_str()?).ok()?)?;
        let confs = u32::try_from(v["confirmations"].as_u64()?).ok()?;
        Some((TxOut::pay(Amount(v["value"].as_u64()?), c), confs))
    }

    fn salida(&self, o: &OutPoint) -> Option<TxOut> {
        let v = bloquear(
            self.0
                .call("getrawtransaction", vec![hx(&o.txid), json!(false)]),
        )
        .ok()?;
        let tx = Transaction::from_bytes(&hex::decode(v.as_str()?).ok()?).ok()?;
        tx.outputs.get(usize::try_from(o.vout).ok()?).cloned()
    }
}

/// Un nodo con su cartera de PRUEBA: paga depósitos, publica y mina.
struct Escena<'a> {
    rpc: &'a Rpc,
    cartera: tokio::sync::Mutex<Cartera>,
    minero: String,
    direcciones: Vec<Hash48>,
}

impl<'a> Escena<'a> {
    async fn nueva(rpc: &'a Rpc) -> Self {
        let cartera = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
        let minero = cartera.texto(&cartera.direcciones()[0]).unwrap();
        let direcciones = cartera.direcciones().iter().map(|d| d.commitment).collect();
        Self {
            rpc,
            cartera: tokio::sync::Mutex::new(cartera),
            minero,
            direcciones,
        }
    }

    fn hechos(&self) -> PorRpc<'_> {
        PorRpc(self.rpc)
    }

    async fn minar(&self, n: u64) {
        self.rpc
            .call("generatetoaddress", vec![json!(n), json!(self.minero)])
            .await
            .unwrap();
    }

    async fn tasa(&self) -> u64 {
        Cartera::tasa_minima(self.rpc).await.unwrap()
    }

    /// Paga `monto` a `compromiso` desde la cartera; devuelve la salida.
    async fn pagar(&self, compromiso: Hash48, monto: u64) -> OutPoint {
        let a = address::encode(ChainParams::regtest().hrp, &compromiso).unwrap();
        let envio = self
            .cartera
            .lock()
            .await
            .preparar_envio(self.rpc, &a, monto, None)
            .await
            .unwrap();
        cartera::enviar(self.rpc, &envio).await.unwrap();
        let vout = envio
            .tx
            .outputs
            .iter()
            .position(|o| o.commitment == compromiso && o.value.0 == monto)
            .unwrap();
        OutPoint {
            txid: ids::txid(&envio.tx),
            vout: u32::try_from(vout).unwrap(),
        }
    }

    /// Depósito de `monto` de la cuenta del usuario `n`, ya en un bloque.
    async fn depositar(&self, p: &Puente, n: u8, monto: u64) -> Deposito {
        let cuenta = id(n);
        let origen = self
            .pagar(p.params().compromiso_deposito(&cuenta), monto)
            .await;
        self.minar(1).await;
        Deposito {
            origen,
            valor: monto,
            cuenta,
        }
    }

    async fn publicar(&self, tx: &Transaction) -> anyhow::Result<Value> {
        self.rpc
            .call(
                "sendrawtransaction",
                vec![json!(hex::encode(tx.to_bytes()))],
            )
            .await
    }

    /// Valor de una salida sin gastar en la cadena (sin mirar la mempool).
    async fn valor(&self, o: &OutPoint) -> Option<u64> {
        let v = self
            .rpc
            .call("gettxout", vec![hx(&o.txid), json!(o.vout), json!(false)])
            .await
            .unwrap();
        v["value"].as_u64()
    }

    /// Crea la salida puente con `reserva` y devuelve el puente, ya confirmado.
    async fn puente(&self, reserva: u64) -> Puente {
        let p = params();
        let origen = self.pagar(p.compromiso_puente(), reserva).await;
        self.minar(1).await;
        Puente::nuevo(p, ChainParams::regtest(), (origen, reserva)).unwrap()
    }

    /// Propone, firma con la federación, publica y mina un bloque. Devuelve la publicación.
    async fn lote(
        &self,
        p: &mut Puente,
        txs: Vec<Firmada>,
        barrer: &[Deposito],
    ) -> Result<quantic_l2_federada::puente::Publicacion, PuenteError> {
        let tasa = self.tasa().await;
        let prop = p.proponer(txs, barrer, &self.hechos(), tasa)?;
        let tx = federacion(&prop.gasto);
        self.publicar(&tx).await.unwrap();
        self.minar(1).await;
        *p = prop.siguiente().clone();
        self.solvente(p).await;
        Ok(prop.publicacion(tx))
    }

    /// La invariante: la salida puente de la cadena vale lo que el puente cree, y alcanza para
    /// todo lo que debe la L2.
    async fn solvente(&self, p: &Puente) {
        let (o, v) = p.vigente();
        assert_eq!(self.valor(&o).await, Some(v), "salida puente en la cadena");
        assert!(
            p.solvente_con(v),
            "la L2 debe {} y el puente tiene {v}",
            p.deuda()
        );
    }
}

async fn nodo(dir: &Path) -> Nodo {
    Nodo::arrancar_libre(&quanticd(), dir, puerto_libre(), "txindex = true\n").await
}

/// Un nodo listo, con monedas maduras en la cartera.
async fn nodo_listo(dir: &Path) -> Nodo {
    let n = nodo(dir).await;
    Escena::nueva(&n.rpc).await.minar(110).await;
    n
}

#[tokio::test(flavor = "multi_thread")]
async fn deposito_barrido_acreditacion_retiro_y_verificador() {
    let dir = Carpeta::new("normal");
    let n = nodo_listo(&dir.0).await;
    let e = Escena::nueva(&n.rpc).await;
    let mut p = e.puente(QTIC).await;
    let inicio = p.clone();
    let fed = p.params().id();
    let dep = e.depositar(&p, 201, 3 * QTIC).await;
    let mut publicadas = Vec::new();

    // Lote 0: barre el depósito. No acredita nada.
    publicadas.push(e.lote(&mut p, vec![], &[dep]).await.unwrap());
    assert_eq!(p.estado().cuenta(&id(201)).saldo, 0);
    assert_eq!(p.deuda(), u128::from(3 * QTIC));

    // Con 1 confirmación del barrido no se acredita.
    let r = e.lote(&mut p, vec![credito(&dep)], &[]).await.unwrap_err();
    assert!(
        matches!(
            r,
            PuenteError::Lote(LoteError::Tx(
                0,
                TxError::DepositoSinFirmeza {
                    tiene: Some(1),
                    necesita: 30
                }
            ))
        ),
        "{r:?}"
    );
    // Con 29, tampoco; con 30, sí.
    e.minar(28).await;
    assert!(e.lote(&mut p, vec![credito(&dep)], &[]).await.is_err());
    e.minar(1).await;
    publicadas.push(e.lote(&mut p, vec![credito(&dep)], &[]).await.unwrap());
    assert_eq!(p.estado().cuenta(&id(201)).saldo, 3 * QTIC);

    // Transferencia y retiro a una dirección de la cadena base.
    let destino = e.direcciones[1];
    let txs = vec![
        pago(201, 202, QTIC, 0, &fed),
        retiro(202, destino, QTIC / 2, 0, &fed),
    ];
    let pub3 = e.lote(&mut p, txs, &[]).await.unwrap();
    let pagado = OutPoint {
        txid: ids::txid(&pub3.tx),
        vout: 0,
    };
    assert_eq!(e.valor(&pagado).await, Some(QTIC / 2));
    assert_eq!(pub3.tx.outputs[0].commitment, destino);
    publicadas.push(pub3);
    assert_eq!(p.estado().cuenta(&id(202)).saldo, QTIC / 2 - 1_000);
    assert_eq!(
        p.deuda(),
        u128::from(3 * QTIC - QTIC / 2),
        "el retiro sale de la deuda"
    );

    // Un verificador independiente reconstruye todo desde lo publicado. Antes de 21
    // confirmaciones no acepta el último lote.
    let mut v = inicio.clone();
    let h = e.hechos();
    v.verificar(&publicadas[0], &h).unwrap();
    assert!(matches!(
        v.verificar(&publicadas[1], &h),
        Err(PuenteError::SinConfirmar { tiene: Some(2), .. })
    ));
    e.minar(19).await;
    v.verificar(&publicadas[1], &h).unwrap();
    assert!(matches!(
        v.verificar(&publicadas[2], &h),
        Err(PuenteError::SinConfirmar {
            tiene: Some(20),
            ..
        })
    ));
    e.minar(1).await;
    v.verificar(&publicadas[2], &h).unwrap();
    assert_eq!(v.estado().raiz(), p.estado().raiz());
    assert_eq!(v.vigente(), p.vigente());
    assert_eq!(v.ultimo(), p.ultimo());

    // Un lote ya aplicado no vale otra vez (no sigue al último).
    assert!(v.verificar(&publicadas[2], &h).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn doble_acreditacion_y_montos_que_no_cuadran() {
    let dir = Carpeta::new("cuadrar");
    let n = nodo_listo(&dir.0).await;
    let e = Escena::nueva(&n.rpc).await;
    let mut p = e.puente(QTIC).await;
    let inicio = p.clone();
    let dep = e.depositar(&p, 201, 2 * QTIC).await;
    let otro = e.depositar(&p, 202, 2 * QTIC).await;
    let b = e.lote(&mut p, vec![], &[dep]).await.unwrap();
    e.minar(30).await;
    let h = e.hechos();
    let tasa = e.tasa().await;

    // Otro monto, otra cuenta, un depósito sin barrer.
    let mas = Deposito {
        valor: dep.valor + 1,
        ..dep
    };
    let ajena = Deposito {
        cuenta: id(203),
        ..dep
    };
    for (d, que) in [(mas, "monto"), (ajena, "cuenta")] {
        let r = p.proponer(vec![credito(&d)], &[], &h, tasa).unwrap_err();
        assert!(matches!(r, PuenteError::NoCuadra(_)), "{que}: {r:?}");
    }
    let r = p.proponer(vec![credito(&otro)], &[], &h, tasa).unwrap_err();
    assert!(
        matches!(
            r,
            PuenteError::Lote(LoteError::Tx(
                0,
                TxError::DepositoSinFirmeza { tiene: None, .. }
            ))
        ),
        "{r:?}"
    );

    // Barrer otra vez el mismo depósito, o dos veces en el mismo lote.
    let r = p.proponer(vec![], &[dep], &h, tasa).unwrap_err();
    assert!(matches!(r, PuenteError::DepositoYaBarrido(_)), "{r:?}");
    let r = p.proponer(vec![], &[otro, otro], &h, tasa).unwrap_err();
    assert!(matches!(r, PuenteError::DepositoYaBarrido(_)), "{r:?}");

    // Un depósito que no es de esa cuenta, o de otro monto, no se barre.
    let r = p
        .proponer(
            vec![],
            &[Deposito {
                cuenta: id(201),
                ..otro
            }],
            &h,
            tasa,
        )
        .unwrap_err();
    assert!(matches!(r, PuenteError::DepositoAusente(_)), "{r:?}");
    let r = p
        .proponer(
            vec![],
            &[Deposito {
                valor: QTIC,
                ..otro
            }],
            &h,
            tasa,
        )
        .unwrap_err();
    assert!(matches!(r, PuenteError::DepositoAusente(_)), "{r:?}");

    // Acreditar dos veces: en el mismo lote y en uno posterior.
    let r = p
        .proponer(vec![credito(&dep), credito(&dep)], &[], &h, tasa)
        .unwrap_err();
    assert!(
        matches!(
            r,
            PuenteError::Lote(LoteError::Tx(1, TxError::DepositoRepetido))
        ),
        "{r:?}"
    );
    let c = e.lote(&mut p, vec![credito(&dep)], &[]).await.unwrap();
    let r = p.proponer(vec![credito(&dep)], &[], &h, tasa).unwrap_err();
    assert!(
        matches!(
            r,
            PuenteError::Lote(LoteError::Tx(0, TxError::DepositoRepetido))
        ),
        "{r:?}"
    );
    let r = p.proponer(vec![], &[dep], &h, tasa).unwrap_err();
    assert!(matches!(r, PuenteError::DepositoYaBarrido(_)), "{r:?}");

    // Un verificador rechaza una publicación cuya transacción no cuadra con el lote.
    e.minar(21).await;
    let mut v = inicio.clone();
    // El barrido publicado con otra cuenta (o con otro monto) para el mismo depósito.
    for mala in [
        Deposito {
            cuenta: id(203),
            ..dep
        },
        Deposito {
            valor: dep.valor - 1,
            ..dep
        },
    ] {
        let mut x = b.clone();
        x.barridos[0] = mala;
        let r = v.clone().verificar(&x, &h).unwrap_err();
        assert!(matches!(r, PuenteError::DepositoAusente(_)), "{r:?}");
    }
    v.verificar(&b, &h).unwrap();
    let mut mala = c.clone();
    mala.tx.outputs[0].value = Amount(mala.tx.outputs[0].value.0 + 1);
    assert!(matches!(
        v.clone().verificar(&mala, &h),
        Err(PuenteError::SinConfirmar { tiene: None, .. })
    ));
    // Con la tx de verdad pero otros datos: depósitos barridos inventados.
    let mut mala = c.clone();
    mala.barridos.push(otro);
    let r = v.clone().verificar(&mala, &h).unwrap_err();
    assert!(matches!(r, PuenteError::TxNoCorresponde(_)), "{r:?}");
    v.verificar(&c, &h).unwrap();
    assert_eq!(v.estado().raiz(), p.estado().raiz());
}

#[tokio::test(flavor = "multi_thread")]
async fn la_l2_nunca_debe_mas_de_lo_que_hay_en_el_puente() {
    let dir = Carpeta::new("solvencia");
    let n = nodo_listo(&dir.0).await;
    let e = Escena::nueva(&n.rpc).await;
    // Sin sobrante para la tarifa: el barrido no se arma, porque la tarifa saldría de lo que
    // se debe a los usuarios.
    let mut p = e.puente(10_000).await;
    let dep = e.depositar(&p, 201, 2 * QTIC).await;
    let r = e.lote(&mut p, vec![], &[dep]).await.unwrap_err();
    assert!(matches!(r, PuenteError::Insolvente { .. }), "{r:?}");

    // Montos por debajo del mínimo de D5 (el barrido costaría más del 1 %).
    let mut p = e.puente(QTIC).await;
    let tasa = e.tasa().await;
    let chico = e.depositar(&p, 202, 50_000).await;
    let r = p.proponer(vec![], &[chico], &e.hechos(), tasa).unwrap_err();
    assert!(matches!(r, PuenteError::MontoChico { .. }), "{r:?}");

    // Un retiro de toda la deuda deja el puente con el sobrante menos las tarifas.
    let fed = p.params().id();
    let dep = e.depositar(&p, 203, 2 * QTIC).await;
    e.lote(&mut p, vec![], &[dep]).await.unwrap();
    e.minar(29).await;
    e.lote(&mut p, vec![credito(&dep)], &[]).await.unwrap();
    let destino = e.direcciones[2];
    e.lote(
        &mut p,
        vec![retiro(203, destino, 2 * QTIC - 1_000, 0, &fed)],
        &[],
    )
    .await
    .unwrap();
    assert_eq!(p.estado().cuenta(&id(203)).saldo, 0);
    // Solo queda la tarifa de la L2, en la cuenta de tarifas.
    assert_eq!(p.deuda(), 1_000);
    // Un retiro de más de lo que hay no se arma.
    let r = p
        .proponer(
            vec![retiro(250, destino, 2_000, 0, &fed)],
            &[],
            &e.hechos(),
            e.tasa().await,
        )
        .unwrap_err();
    assert!(
        matches!(r, PuenteError::Lote(LoteError::Tx(0, TxError::Fondos))),
        "{r:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn reembolso_antes_y_despues_del_barrido() {
    let dir = Carpeta::new("reembolso");
    let n = nodo_listo(&dir.0).await;
    let e = Escena::nueva(&n.rpc).await;
    let mut p = e.puente(QTIC).await;
    let destino = e.direcciones[3];
    let tasa = e.tasa().await;

    // Un depósito sin barrer: el reembolso no vale antes de T_d, y después sí.
    let libre = e.depositar(&p, 201, 2 * QTIC).await;
    let barrido = e.depositar(&p, 202, 2 * QTIC).await;
    // Barrer pronto: con 1 o 2 confirmaciones hay margen.
    e.lote(&mut p, vec![], &[barrido]).await.unwrap();
    let g = p.reembolso(&libre, destino, tasa).unwrap();
    let r = firmar(&g, [201]).unwrap();
    assert!(e.publicar(&r).await.is_err(), "reembolso antes de T_d");

    // Pasado el margen, la federación ya no barre: el reembolso vencería antes de que el
    // barrido quede firme.
    e.minar(10).await;
    let r2 = p.proponer(vec![], &[libre], &e.hechos(), tasa).unwrap_err();
    assert!(matches!(r2, PuenteError::FueraDePlazo(..)), "{r2:?}");

    e.minar(u64::from(T_D)).await;
    // Firmado por otra llave no vale.
    assert_eq!(g.firmar(&llave(202)).unwrap_err(), PuenteError::NoFirmante);
    e.publicar(&r).await.unwrap();
    e.minar(1).await;
    let pagado = OutPoint {
        txid: ids::txid(&r),
        vout: 0,
    };
    assert!(e.valor(&pagado).await.is_some());
    // Ya reembolsado: no se puede barrer ni acreditar.
    let r3 = p.proponer(vec![], &[libre], &e.hechos(), tasa).unwrap_err();
    assert!(matches!(r3, PuenteError::DepositoAusente(_)), "{r3:?}");

    // El barrido: su reembolso ya no existe en la cadena, aunque haya pasado T_d.
    let g = p.reembolso(&barrido, destino, tasa).unwrap();
    let r = firmar(&g, [202]).unwrap();
    assert!(
        e.publicar(&r).await.is_err(),
        "reembolso de un depósito barrido"
    );
    e.lote(&mut p, vec![credito(&barrido)], &[]).await.unwrap();
    assert_eq!(p.estado().cuenta(&id(202)).saldo, 2 * QTIC);
    assert!(e.publicar(&r).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn firmas_insuficientes() {
    let dir = Carpeta::new("firmas");
    let n = nodo_listo(&dir.0).await;
    let e = Escena::nueva(&n.rpc).await;
    let p = e.puente(QTIC).await;
    let dep = e.depositar(&p, 201, 2 * QTIC).await;
    let prop = p
        .proponer(vec![], &[dep], &e.hechos(), e.tasa().await)
        .unwrap();
    let g = &prop.gasto;

    // 10 de 15 no alcanzan; tampoco 11 con una repetida.
    let r = firmar(g, 1..=10).unwrap_err();
    assert_eq!(
        r,
        PuenteError::FirmasInsuficientes {
            tiene: 10,
            pide: 11
        }
    );
    let r = firmar(g, (1..=10).chain([10])).unwrap_err();
    assert_eq!(
        r,
        PuenteError::FirmasInsuficientes {
            tiene: 10,
            pide: 11
        }
    );
    // Ni el consejo ni un usuario firman el gasto normal.
    assert_eq!(g.firmar(&llave(101)).unwrap_err(), PuenteError::NoFirmante);
    assert_eq!(g.firmar(&llave(201)).unwrap_err(), PuenteError::NoFirmante);

    // Armado a mano con 10 firmas: la cadena base lo rechaza.
    let tx = firmar(g, 1..=11).unwrap();
    let mut corta = tx.clone();
    for i in &mut corta.inputs {
        let mut items = i.witness.0.clone();
        items.pop();
        let sel = u16::from_le_bytes([items[3][0], items[3][1]]) & !(1 << 10);
        items[3] = sel.to_le_bytes().to_vec();
        i.witness = Witness(items);
    }
    assert!(e.publicar(&corta).await.is_err(), "10 firmas");
    // Una firma cambiada, tampoco.
    let mut mala = tx.clone();
    let ultimo = mala.inputs[0].witness.0.last_mut().unwrap();
    let n = ultimo.len();
    ultimo[n - 1] ^= 1;
    assert!(e.publicar(&mala).await.is_err(), "firma alterada");
    // Con 11 de verdad, sí.
    e.publicar(&tx).await.unwrap();
    e.minar(1).await;
    e.solvente(prop.siguiente()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retiro_repetido() {
    let dir = Carpeta::new("retiro");
    let n = nodo_listo(&dir.0).await;
    let e = Escena::nueva(&n.rpc).await;
    let mut p = e.puente(QTIC).await;
    let fed = p.params().id();
    let dep = e.depositar(&p, 201, 3 * QTIC).await;
    e.lote(&mut p, vec![], &[dep]).await.unwrap();
    e.minar(29).await;
    e.lote(&mut p, vec![credito(&dep)], &[]).await.unwrap();

    let destino = e.direcciones[4];
    let r = retiro(201, destino, QTIC, 0, &fed);
    let pb = e.lote(&mut p, vec![r.clone()], &[]).await.unwrap();
    let saldo = p.estado().cuenta(&id(201)).saldo;
    assert_eq!(saldo, 2 * QTIC - 1_000);

    // El mismo retiro firmado no entra otra vez: su nonce ya se usó.
    let tasa = e.tasa().await;
    let err = p
        .proponer(vec![r.clone()], &[], &e.hechos(), tasa)
        .unwrap_err();
    assert!(
        matches!(
            err,
            PuenteError::Lote(LoteError::Tx(
                0,
                TxError::Nonce {
                    dado: 0,
                    esperado: 1
                }
            ))
        ),
        "{err:?}"
    );
    // La misma transacción de lote no se puede volver a minar: ya gastó la salida puente.
    assert!(e.publicar(&pb.tx).await.is_err());
    e.minar(1).await;
    assert_eq!(p.estado().cuenta(&id(201)).saldo, saldo);
    e.solvente(&p).await;
    // Un retiro firmado para otra federación no vale en esta.
    let otra = retiro(201, destino, QTIC, 1, &Hash48([7; 48]));
    let err = p.proponer(vec![otra], &[], &e.hechos(), tasa).unwrap_err();
    assert!(
        matches!(
            err,
            PuenteError::Lote(LoteError::Tx(0, TxError::FirmaInvalida))
        ),
        "{err:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn emergencia_solo_despues_de_t_r() {
    let dir = Carpeta::new("emergencia");
    let n = nodo_listo(&dir.0).await;
    let e = Escena::nueva(&n.rpc).await;
    let mut p = e.puente(QTIC).await;
    let fed = p.params().id();
    let a = e.depositar(&p, 201, 3 * QTIC).await;
    let b = e.depositar(&p, 202, 2 * QTIC).await;
    e.lote(&mut p, vec![], &[a]).await.unwrap();
    e.minar(29).await;
    // Acredita `a`, barre `b` (queda pendiente) y mueve saldo.
    e.lote(
        &mut p,
        vec![credito(&a), pago(201, 203, QTIC, 0, &fed)],
        &[],
    )
    .await
    .unwrap();
    let tasa = e.tasa().await;
    // `b` ya tiene 31 confirmaciones: pasado el margen de T_d. Se deposita otro para barrer.
    assert!(matches!(
        p.proponer(vec![], &[b], &e.hechos(), tasa),
        Err(PuenteError::FueraDePlazo(..))
    ));
    let c = e.depositar(&p, 204, 2 * QTIC).await;
    e.lote(&mut p, vec![], &[c]).await.unwrap();

    let reparto = p.reparto();
    let debe: u64 = reparto.iter().map(|r| r.1).sum();
    assert_eq!(u128::from(debe), p.deuda());
    assert!(reparto.contains(&(compromiso_de_cuenta(&id(204)), 2 * QTIC)));
    assert!(reparto.contains(&(compromiso_de_cuenta(&id(203)), QTIC)));
    let sobrante = e.direcciones[5];
    let g = p.emergencia(&reparto, sobrante, tasa).unwrap();

    // La federación no firma la emergencia, y 4 del consejo no alcanzan.
    assert_eq!(g.firmar(&llave(1)).unwrap_err(), PuenteError::NoFirmante);
    assert_eq!(
        firmar(&g, 101..=104).unwrap_err(),
        PuenteError::FirmasInsuficientes { tiene: 4, pide: 5 }
    );
    let tx = firmar(&g, 101..=105).unwrap();
    // Antes de T_r no vale.
    e.minar(u64::from(T_R) - 3).await;
    assert!(e.publicar(&tx).await.is_err(), "emergencia antes de T_r");

    // Un lote nuevo (aunque vacío) reinicia el plazo: la emergencia vieja ya no gasta nada.
    e.lote(&mut p, vec![], &[]).await.unwrap();
    e.minar(5).await;
    assert!(
        e.publicar(&tx).await.is_err(),
        "emergencia sobre una salida gastada"
    );
    let g = p.emergencia(&p.reparto(), sobrante, tasa).unwrap();
    let tx = firmar(&g, 103..=107).unwrap();
    assert!(e.publicar(&tx).await.is_err(), "el plazo empezó de nuevo");
    e.minar(u64::from(T_R)).await;
    e.publicar(&tx).await.unwrap();
    e.minar(1).await;
    let txid = ids::txid(&tx);
    for (i, (c, v)) in p.reparto().iter().enumerate() {
        let o = OutPoint {
            txid,
            vout: u32::try_from(i).unwrap(),
        };
        assert_eq!(e.valor(&o).await, Some(*v));
        assert_eq!(tx.outputs[i].commitment, *c);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reorganizacion_deshace_el_barrido_y_no_se_acredita() {
    let red = Red::arrancar(
        quanticd().to_str().unwrap(),
        "puente-l2",
        "txindex = true\n",
    )
    .await;
    let e = Escena::nueva(&red.nodos[0].rpc).await;
    let lejos = Escena::nueva(&red.nodos[2].rpc).await;
    let a0 = e.minero.clone();
    let punta = red.minar(0, 110, &a0, &[0, 1, 2, 3]).await;
    red.esperar_punta(&[0, 1, 2, 3], &punta).await;
    let p0 = e.puente(QTIC).await;
    let dep = e.depositar(&p0, 201, 2 * QTIC).await;
    let punta = e.rpc.call("getbestblockhash", vec![]).await.unwrap();
    red.esperar_punta(&[0, 1, 2, 3], punta.as_str().unwrap())
        .await;

    // Partida la red, el barrido solo llega a un lado y se confirma ahí.
    red.partir().await;
    let mut p = p0.clone();
    let tasa = e.tasa().await;
    let prop = p.proponer(vec![], &[dep], &e.hechos(), tasa).unwrap();
    let barrido = federacion(&prop.gasto);
    e.publicar(&barrido).await.unwrap();
    red.minar(0, 3, &a0, &[0, 1]).await;
    p = prop.siguiente().clone();
    assert_eq!(e.hechos().confirmaciones(&ids::txid(&barrido)), Some(3));
    // El otro lado mina más.
    let ganador = red.minar(2, 6, &lejos.minero, &[2, 3]).await;
    red.unir().await;
    red.esperar_punta(&[0, 1, 2, 3], &ganador).await;

    // El barrido se perdió: el depósito no se puede acreditar, aunque se minen bloques.
    assert_eq!(e.hechos().confirmaciones(&ids::txid(&barrido)), None);
    let r = p
        .proponer(vec![credito(&dep)], &[], &e.hechos(), tasa)
        .unwrap_err();
    assert!(
        matches!(
            r,
            PuenteError::Lote(LoteError::Tx(
                0,
                TxError::DepositoSinFirmeza { tiene: None, .. }
            ))
        ),
        "{r:?}"
    );
    // La federación vuelve a publicar la misma transacción (si no volvió sola a la mempool).
    let _ = e.publicar(&barrido).await;
    red.minar(0, 29, &a0, &[0, 1, 2, 3]).await;
    let c = e.hechos().confirmaciones(&ids::txid(&barrido));
    assert!(c.is_some_and(|c| c < 30), "{c:?}");
    assert!(
        p.proponer(vec![credito(&dep)], &[], &e.hechos(), tasa)
            .is_err()
    );
    let punta = red
        .minar(0, 30 - u64::from(c.unwrap()), &a0, &[0, 1, 2, 3])
        .await;
    red.esperar_punta(&[0, 1, 2, 3], &punta).await;
    let prop = p
        .proponer(vec![credito(&dep)], &[], &e.hechos(), e.tasa().await)
        .unwrap();
    e.publicar(&federacion(&prop.gasto)).await.unwrap();
    red.minar(0, 1, &a0, &[0, 1, 2, 3]).await;
    p = prop.siguiente().clone();
    e.solvente(&p).await;
    assert_eq!(p.estado().cuenta(&id(201)).saldo, 2 * QTIC);
    // El otro lado de la red ve lo mismo.
    lejos.solvente(&p).await;
}
