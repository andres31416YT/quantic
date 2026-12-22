//! Prototipo de la L2 federada: casos válidos, casos inválidos y vectores del encabezado. Datos
//! de prueba, sin valor.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::HashMap;

use quantic_crypto::{hybrid, mldsa, schnorr};
use quantic_l2_federada::{
    CONFIRMACIONES_DEPOSITO, CONFIRMACIONES_MIN, CadenaBase, ConfigError, Configuracion, Cuenta,
    EncabezadoLote, Estado, Firmada, Lote, LoteError, MAX_REORG, Tx, TxError, tx::id_de,
};
use quantic_primitives::{Hash48, OutPoint};

const FED: Hash48 = Hash48([0xFE; 48]);
const TARIFAS: Hash48 = Hash48([0x7A; 48]);

/// Cadena base en la que todo depósito ya está barrido con las confirmaciones decididas.
struct Firme;

impl CadenaBase for Firme {
    fn confirmaciones_del_barrido(&self, _: &OutPoint) -> Option<u32> {
        Some(CONFIRMACIONES_DEPOSITO)
    }
}

/// Cadena base con las confirmaciones de cada barrido dadas a mano; lo que no está, sin barrer.
struct Tabla(HashMap<(Hash48, u32), u32>);

impl CadenaBase for Tabla {
    fn confirmaciones_del_barrido(&self, o: &OutPoint) -> Option<u32> {
        self.0.get(&(o.txid, o.vout)).copied()
    }
}

fn llave(n: u8) -> hybrid::SecretKey {
    hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[n; 32]).unwrap(),
        mldsa: mldsa::SecretKey::from_seed(&[n; 32]),
    }
}

fn id(n: u8) -> Hash48 {
    id_de(&llave(n).public())
}

fn estado() -> Estado {
    Estado::nuevo(Configuracion {
        federacion: FED,
        miembros: (100..103).map(id).collect(),
        k: 2,
        cuenta_tarifas: TARIFAS,
        confirmaciones_deposito: CONFIRMACIONES_DEPOSITO,
    })
    .unwrap()
}

fn deposito(a: u8, n: u8, monto: u64) -> Firmada {
    Firmada {
        tx: Tx::Deposito {
            a: id(a),
            origen: OutPoint {
                txid: Hash48([n; 48]),
                vout: 0,
            },
            monto,
        },
        firma: None,
    }
}

fn pago(de: u8, a: u8, monto: u64, tarifa: u64, nonce: u64) -> Tx {
    Tx::Transferencia {
        de: id(de),
        a: id(a),
        monto,
        tarifa,
        nonce,
    }
}

fn firma(tx: Tx, n: u8) -> Firmada {
    Firmada::firmar(tx, &llave(n), &FED).unwrap()
}

/// Estado con 1 000 en la cuenta de la llave 1.
fn con_fondos() -> Estado {
    let mut e = estado();
    e.aplicar(&deposito(1, 1, 1_000), &Firme).unwrap();
    e
}

#[test]
fn deposito_transferencia_y_retiro() {
    let mut e = con_fondos();
    assert_eq!(
        e.aplicar(&firma(pago(1, 2, 300, 10, 0), 1), &Firme),
        Ok(None)
    );
    let destino = Hash48([0xD5; 48]);
    let retiro = Tx::Retiro {
        de: id(2),
        destino,
        monto: 100,
        tarifa: 5,
        nonce: 0,
    };
    assert_eq!(
        e.aplicar(&firma(retiro, 2), &Firme),
        Ok(Some((destino, 100)))
    );
    assert_eq!(
        e.cuenta(&id(1)),
        Cuenta {
            saldo: 690,
            nonce: 1
        }
    );
    assert_eq!(
        e.cuenta(&id(2)),
        Cuenta {
            saldo: 195,
            nonce: 1
        }
    );
    assert_eq!(e.cuenta(&TARIFAS).saldo, 15);
    // Lo depositado = lo que queda + lo retirado.
    assert_eq!(e.total() + 100, 1_000);
}

/// Cada caso falla por un solo motivo y no cambia el estado.
#[test]
fn transacciones_invalidas_no_cambian_nada() {
    let base = con_fondos();
    let mut alterada = firma(pago(1, 2, 300, 0, 0), 1);
    if let Some((_, s)) = &mut alterada.firma {
        s.mldsa[10] ^= 1;
    }
    let otra_federacion =
        Firmada::firmar(pago(1, 2, 300, 0, 0), &llave(1), &Hash48([1; 48])).unwrap();
    let mut sin_firma = firma(pago(1, 2, 300, 0, 0), 1);
    sin_firma.firma = None;
    let mut deposito_firmado = deposito(2, 9, 5);
    deposito_firmado.firma = firma(pago(1, 2, 1, 0, 0), 1).firma;
    let casos: Vec<(&str, Firmada, TxError)> = vec![
        (
            "firma de otra cuenta",
            firma(pago(1, 2, 300, 0, 0), 2),
            TxError::LlaveAjena,
        ),
        ("firma alterada", alterada, TxError::FirmaInvalida),
        (
            "firmada para otra federación",
            otra_federacion,
            TxError::FirmaInvalida,
        ),
        ("sin firma", sin_firma, TxError::SinFirma),
        ("depósito con firma", deposito_firmado, TxError::FirmaDeMas),
        (
            "nonce viejo o futuro",
            firma(pago(1, 2, 300, 0, 1), 1),
            TxError::Nonce {
                dado: 1,
                esperado: 0,
            },
        ),
        (
            "monto cero",
            firma(pago(1, 2, 0, 5, 0), 1),
            TxError::MontoCero,
        ),
        (
            "un quanta de más",
            firma(pago(1, 2, 991, 10, 0), 1),
            TxError::Fondos,
        ),
        (
            "monto + tarifa desborda",
            firma(pago(1, 2, u64::MAX, 1, 0), 1),
            TxError::Fondos,
        ),
        (
            "cuenta sin fondos",
            firma(pago(3, 2, 1, 0, 0), 3),
            TxError::Fondos,
        ),
        (
            "depósito repetido",
            deposito(2, 1, 5),
            TxError::DepositoRepetido,
        ),
        ("depósito de cero", deposito(2, 8, 0), TxError::MontoCero),
        (
            "depósito por encima del tope de monedas",
            deposito(1, 7, 3_000_000_000_000_000),
            TxError::Fondos,
        ),
    ];
    for (nombre, tx, error) in casos {
        let mut e = base.clone();
        assert_eq!(e.aplicar(&tx, &Firme), Err(error), "{nombre}");
        assert_eq!(e, base, "{nombre}: cambió el estado");
    }
    // El último quanta sí alcanza.
    assert!(
        base.clone()
            .aplicar(&firma(pago(1, 2, 990, 10, 0), 1), &Firme)
            .is_ok()
    );
}

#[test]
fn una_transaccion_no_se_repite() {
    let mut e = con_fondos();
    let t = firma(pago(1, 2, 100, 0, 0), 1);
    e.aplicar(&t, &Firme).unwrap();
    assert_eq!(
        e.aplicar(&t, &Firme),
        Err(TxError::Nonce {
            dado: 0,
            esperado: 1
        })
    );
}

#[test]
fn la_raiz_del_estado_cubre_todo_y_no_depende_del_orden() {
    let mut a = estado();
    let mut b = estado();
    a.aplicar(&deposito(1, 1, 10), &Firme).unwrap();
    a.aplicar(&deposito(2, 2, 20), &Firme).unwrap();
    b.aplicar(&deposito(2, 2, 20), &Firme).unwrap();
    b.aplicar(&deposito(1, 1, 10), &Firme).unwrap();
    assert_eq!(a.raiz(), b.raiz());
    // Cambian la raíz: un saldo, un depósito acreditado, la configuración.
    let mut c = a.clone();
    c.aplicar(&deposito(1, 3, 1), &Firme).unwrap();
    assert_ne!(c.raiz(), a.raiz());
    let mut otra = estado();
    otra.aplicar(&deposito(1, 1, 10), &Firme).unwrap();
    otra.aplicar(&deposito(2, 4, 20), &Firme).unwrap();
    assert_ne!(otra.raiz(), a.raiz(), "mismo saldo, otro depósito");
    let mut cfg31 = a.config().clone();
    cfg31.confirmaciones_deposito = 25;
    let mut e31 = Estado::nuevo(cfg31).unwrap();
    e31.aplicar(&deposito(1, 1, 10), &Firme).unwrap();
    e31.aplicar(&deposito(2, 2, 20), &Firme).unwrap();
    assert_ne!(
        e31.raiz(),
        a.raiz(),
        "las confirmaciones de depósito están en la raíz"
    );
    let mut cfg = a.config().clone();
    cfg.k = 3;
    let mut d = Estado::nuevo(cfg).unwrap();
    d.aplicar(&deposito(1, 1, 10), &Firme).unwrap();
    d.aplicar(&deposito(2, 2, 20), &Firme).unwrap();
    assert_ne!(d.raiz(), a.raiz());
}

#[test]
fn una_cuenta_sin_saldo_sigue_si_tiene_nonce() {
    // Retirarlo todo deja el saldo en 0, pero el nonce queda en 1: la cuenta sigue en el estado,
    // o su transacción se podría repetir.
    let mut e = estado();
    let vacio = estado().raiz();
    e.aplicar(&deposito(1, 1, 10), &Firme).unwrap();
    let retiro = Tx::Retiro {
        de: id(1),
        destino: Hash48([1; 48]),
        monto: 10,
        tarifa: 0,
        nonce: 0,
    };
    e.aplicar(&firma(retiro, 1), &Firme).unwrap();
    assert_eq!(e.cuenta(&id(1)), Cuenta { saldo: 0, nonce: 1 });
    assert_ne!(e.raiz(), vacio);
}

#[test]
fn lotes_encadenados_y_su_verificacion() {
    let mut fed = estado();
    let mut verificador = estado();
    let l0 = Lote::armar(&mut fed, None, vec![deposito(1, 1, 1_000)], &Firme).unwrap();
    let txs = vec![
        firma(pago(1, 2, 300, 10, 0), 1),
        firma(
            Tx::Retiro {
                de: id(1),
                destino: Hash48([0xD5; 48]),
                monto: 50,
                tarifa: 1,
                nonce: 1,
            },
            1,
        ),
    ];
    let l1 = Lote::armar(&mut fed, Some(&l0.encabezado), txs, &Firme).unwrap();
    assert_eq!(l0.encabezado.numero, 0);
    assert_eq!(l0.encabezado.anterior, [0; 32]);
    assert_eq!(l1.encabezado.numero, 1);
    assert_eq!(l1.encabezado.anterior, l0.encabezado.raiz());
    assert_eq!(l1.retiros, vec![(Hash48([0xD5; 48]), 50)]);
    assert_eq!(l1.encabezado.raiz_estado, fed.raiz());
    l0.verificar(&mut verificador, None, &Firme).unwrap();
    l1.verificar(&mut verificador, Some(&l0.encabezado), &Firme)
        .unwrap();
    assert_eq!(verificador, fed);
}

#[test]
fn un_lote_con_una_transaccion_invalida_no_se_arma() {
    let mut e = con_fondos();
    let antes = e.clone();
    let txs = vec![
        firma(pago(1, 2, 100, 0, 0), 1),
        firma(pago(1, 2, 100, 0, 0), 1), // repite el nonce 0
    ];
    assert_eq!(
        Lote::armar(&mut e, None, txs, &Firme),
        Err(LoteError::Tx(
            1,
            TxError::Nonce {
                dado: 0,
                esperado: 1
            }
        ))
    );
    assert_eq!(e, antes, "ni siquiera la primera queda aplicada");
}

/// Un verificador rechaza cualquier lote que no cuadre, y su estado no cambia.
#[test]
fn lotes_invalidos_para_un_verificador() {
    let mut fed = estado();
    let l0 = Lote::armar(&mut fed, None, vec![deposito(1, 1, 1_000)], &Firme).unwrap();
    let base = {
        let mut v = estado();
        l0.verificar(&mut v, None, &Firme).unwrap();
        v
    };
    let bueno = Lote::armar(
        &mut fed.clone(),
        Some(&l0.encabezado),
        vec![
            firma(pago(1, 2, 300, 0, 0), 1),
            firma(pago(1, 3, 200, 0, 1), 1),
        ],
        &Firme,
    )
    .unwrap();
    let mut casos: Vec<(&str, Lote, LoteError)> = Vec::new();
    let mut m = |nombre, f: &dyn Fn(&mut Lote), error| {
        let mut l = bueno.clone();
        f(&mut l);
        casos.push((nombre, l, error));
    };
    m(
        "número salteado",
        &|l| l.encabezado.numero = 2,
        LoteError::NoSigue,
    );
    m(
        "otro anterior",
        &|l| l.encabezado.anterior[0] ^= 1,
        LoteError::NoSigue,
    );
    m(
        "otra federación",
        &|l| l.encabezado.federacion.0[0] ^= 1,
        LoteError::NoSigue,
    );
    m(
        "otra versión",
        &|l| l.encabezado.version = 2,
        LoteError::NoSigue,
    );
    m(
        "raíz del estado falsa",
        &|l| l.encabezado.raiz_estado.0[0] ^= 1,
        LoteError::Raices,
    );
    m(
        "raíz de las tx falsa",
        &|l| l.encabezado.raiz_txs.0[0] ^= 1,
        LoteError::Raices,
    );
    m(
        "falta una tx",
        &|l| {
            l.txs.pop();
        },
        LoteError::Raices,
    );
    m(
        "tx reordenadas",
        &|l| l.txs.swap(0, 1),
        LoteError::Tx(
            0,
            TxError::Nonce {
                dado: 1,
                esperado: 0,
            },
        ),
    );
    m(
        "un retiro inventado",
        &|l| l.retiros.push((Hash48([9; 48]), 1)),
        LoteError::Raices,
    );
    m(
        "monto cambiado tras firmar",
        &|l| {
            if let Tx::Transferencia { monto, .. } = &mut l.txs[0].tx {
                *monto += 1;
            }
        },
        LoteError::Tx(0, TxError::FirmaInvalida),
    );
    for (nombre, lote, error) in casos {
        let mut v = base.clone();
        assert_eq!(
            lote.verificar(&mut v, Some(&l0.encabezado), &Firme),
            Err(error),
            "{nombre}"
        );
        assert_eq!(v, base, "{nombre}: cambió el estado");
    }
    // Y el bueno, sí.
    let mut v = base.clone();
    bueno
        .verificar(&mut v, Some(&l0.encabezado), &Firme)
        .unwrap();
}

/// El encabezado y su raíz coinciden con los vectores del generador Python independiente.
#[test]
fn vectores_del_encabezado_de_lote() {
    let ruta = concat!(env!("CARGO_MANIFEST_DIR"), "/../spec/vectors/lote_l2.json");
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(ruta).unwrap()).unwrap();
    let h48 = |c: &serde_json::Value| {
        Hash48(
            hex::decode(c.as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        )
    };
    let casos = v["casos"].as_array().unwrap();
    assert!(casos.len() >= 8);
    for c in casos {
        let e = EncabezadoLote {
            version: u32::try_from(c["version"].as_u64().unwrap()).unwrap(),
            federacion: h48(&c["federacion"]),
            numero: c["numero"].as_str().unwrap().parse().unwrap(),
            raiz_estado: h48(&c["raiz_estado"]),
            raiz_txs: h48(&c["raiz_txs"]),
            anterior: hex::decode(c["anterior"].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        };
        assert_eq!(
            hex::encode(e.to_bytes()),
            c["hex"].as_str().unwrap(),
            "{}",
            c["nombre"]
        );
        assert_eq!(
            hex::encode(e.raiz()),
            c["raiz"].as_str().unwrap(),
            "{}",
            c["nombre"]
        );
    }
}

/// Si el débito cabe pero el crédito pasaría del tope de monedas, no se aplica nada: ni el
/// débito, ni el nonce, ni la tarifa.
#[test]
fn una_transaccion_que_falla_a_medias_no_deja_rastro() {
    const TOPE: u64 = 3_000_000_000_000_000;
    let mut e = con_fondos();
    e.aplicar(&deposito(2, 2, TOPE), &Firme).unwrap();
    let antes = e.clone();
    assert_eq!(
        e.aplicar(&firma(pago(1, 2, 1, 1, 0), 1), &Firme),
        Err(TxError::Fondos)
    );
    assert_eq!(e, antes);
}

/// D4: un depósito se acredita solo si su barrido ya no se puede deshacer, así que ya no se puede
/// reembolsar. Sin barrido o con pocas confirmaciones, se rechaza y el estado no cambia.
#[test]
fn un_deposito_solo_se_acredita_con_el_barrido_firme() {
    let base = estado(); // pide CONFIRMACIONES_DEPOSITO = 30
    let origen = (Hash48([5; 48]), 0);
    for (tiene, vale) in [
        (None, false),
        (Some(0), false),
        (Some(1), false),
        (Some(MAX_REORG), false),
        (Some(CONFIRMACIONES_MIN), false), // el mínimo absoluto no alcanza si la config pide 30
        (Some(29), false),
        (Some(CONFIRMACIONES_DEPOSITO), true),
        (Some(500), true),
    ] {
        let cadena = Tabla(tiene.map(|c| (origen, c)).into_iter().collect());
        let mut e = base.clone();
        let r = e.aplicar(&deposito(1, 5, 10), &cadena);
        if vale {
            assert_eq!(r, Ok(None), "{tiene:?}");
            assert_eq!(e.cuenta(&id(1)).saldo, 10);
        } else {
            assert_eq!(
                r,
                Err(TxError::DepositoSinFirmeza {
                    tiene,
                    necesita: CONFIRMACIONES_DEPOSITO
                }),
                "{tiene:?}"
            );
            assert_eq!(e, base, "{tiene:?}: cambió el estado");
        }
    }
    // Un barrido de otro outpoint no cuenta.
    let otra = Tabla(HashMap::from([((Hash48([5; 48]), 1), 100)]));
    assert!(base.clone().aplicar(&deposito(1, 5, 10), &otra).is_err());
}

/// La configuración no puede pedir menos de 21 confirmaciones (una más que la reorganización
/// máxima) ni un umbral imposible.
#[test]
fn configuraciones_que_no_se_aceptan() {
    let cfg = |k: u8, n: u8, conf: u32| Configuracion {
        federacion: FED,
        miembros: (0..n).map(|i| Hash48([i; 48])).collect(),
        k,
        cuenta_tarifas: TARIFAS,
        confirmaciones_deposito: conf,
    };
    for conf in [0, 1, MAX_REORG] {
        assert_eq!(
            Estado::nuevo(cfg(2, 3, conf)),
            Err(ConfigError::Confirmaciones(conf))
        );
    }
    assert!(Estado::nuevo(cfg(2, 3, CONFIRMACIONES_MIN)).is_ok());
    assert_eq!(
        Estado::nuevo(cfg(0, 3, 30)),
        Err(ConfigError::Umbral { k: 0, n: 3 })
    );
    assert_eq!(
        Estado::nuevo(cfg(4, 3, 30)),
        Err(ConfigError::Umbral { k: 4, n: 3 })
    );
    assert_eq!(
        Estado::nuevo(cfg(12, 17, 30)),
        Err(ConfigError::Umbral { k: 12, n: 17 })
    );
    assert!(Estado::nuevo(cfg(12, 16, 30)).is_ok());
    assert!(Estado::nuevo(cfg(3, 3, 30)).is_ok());
}

/// El mínimo sale de la regla de consenso: si `max_reorg_depth` cambiara, esta prueba lo avisa.
#[test]
fn el_minimo_sigue_a_la_reorganizacion_maxima_del_consenso() {
    use quantic_consensus::params::ChainParams;
    for p in [
        ChainParams::mainnet(),
        ChainParams::testnet(),
        ChainParams::regtest(),
    ] {
        assert_eq!(u64::from(MAX_REORG), p.max_reorg_depth);
    }
    assert_eq!(CONFIRMACIONES_MIN, MAX_REORG + 1);
    // Lo decidido (D4): 30, más que el mínimo.
    assert_eq!(CONFIRMACIONES_DEPOSITO, 30);
}

/// Cada verificador mira su propia cadena: si en ella el barrido todavía es reciente (por
/// ejemplo, tras una reorganización), rechaza el lote aunque la federación lo viera firme.
#[test]
fn el_verificador_comprueba_el_barrido_en_su_cadena() {
    let mut fed = estado();
    let lote = Lote::armar(&mut fed, None, vec![deposito(1, 5, 10)], &Firme).unwrap();
    let reciente = Tabla(HashMap::from([((Hash48([5; 48]), 0), 3)]));
    let mut v = estado();
    assert_eq!(
        lote.verificar(&mut v, None, &reciente),
        Err(LoteError::Tx(
            0,
            TxError::DepositoSinFirmeza {
                tiene: Some(3),
                necesita: CONFIRMACIONES_DEPOSITO
            }
        ))
    );
    assert_eq!(v, estado());
    lote.verificar(&mut v, None, &Firme).unwrap();
}
