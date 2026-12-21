//! Prototipo de la L2 federada: casos válidos, casos inválidos y vectores del encabezado. Datos
//! de prueba, sin valor.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use quantic_crypto::{hybrid, mldsa, schnorr};
use quantic_l2_federada::{
    Configuracion, Cuenta, EncabezadoLote, Estado, Firmada, Lote, LoteError, Tx, TxError, tx::id_de,
};
use quantic_primitives::{Hash48, OutPoint};

const FED: Hash48 = Hash48([0xFE; 48]);
const TARIFAS: Hash48 = Hash48([0x7A; 48]);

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
    })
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
    e.aplicar(&deposito(1, 1, 1_000)).unwrap();
    e
}

#[test]
fn deposito_transferencia_y_retiro() {
    let mut e = con_fondos();
    assert_eq!(e.aplicar(&firma(pago(1, 2, 300, 10, 0), 1)), Ok(None));
    let destino = Hash48([0xD5; 48]);
    let retiro = Tx::Retiro {
        de: id(2),
        destino,
        monto: 100,
        tarifa: 5,
        nonce: 0,
    };
    assert_eq!(e.aplicar(&firma(retiro, 2)), Ok(Some((destino, 100))));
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
        assert_eq!(e.aplicar(&tx), Err(error), "{nombre}");
        assert_eq!(e, base, "{nombre}: cambió el estado");
    }
    // El último quanta sí alcanza.
    assert!(
        base.clone()
            .aplicar(&firma(pago(1, 2, 990, 10, 0), 1))
            .is_ok()
    );
}

#[test]
fn una_transaccion_no_se_repite() {
    let mut e = con_fondos();
    let t = firma(pago(1, 2, 100, 0, 0), 1);
    e.aplicar(&t).unwrap();
    assert_eq!(
        e.aplicar(&t),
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
    a.aplicar(&deposito(1, 1, 10)).unwrap();
    a.aplicar(&deposito(2, 2, 20)).unwrap();
    b.aplicar(&deposito(2, 2, 20)).unwrap();
    b.aplicar(&deposito(1, 1, 10)).unwrap();
    assert_eq!(a.raiz(), b.raiz());
    // Cambian la raíz: un saldo, un depósito acreditado, la configuración.
    let mut c = a.clone();
    c.aplicar(&deposito(1, 3, 1)).unwrap();
    assert_ne!(c.raiz(), a.raiz());
    let mut otra = estado();
    otra.aplicar(&deposito(1, 1, 10)).unwrap();
    otra.aplicar(&deposito(2, 4, 20)).unwrap();
    assert_ne!(otra.raiz(), a.raiz(), "mismo saldo, otro depósito");
    let mut cfg = a.config().clone();
    cfg.k = 3;
    let mut d = Estado::nuevo(cfg);
    d.aplicar(&deposito(1, 1, 10)).unwrap();
    d.aplicar(&deposito(2, 2, 20)).unwrap();
    assert_ne!(d.raiz(), a.raiz());
}

#[test]
fn una_cuenta_sin_saldo_sigue_si_tiene_nonce() {
    // Retirarlo todo deja el saldo en 0, pero el nonce queda en 1: la cuenta sigue en el estado,
    // o su transacción se podría repetir.
    let mut e = estado();
    let vacio = estado().raiz();
    e.aplicar(&deposito(1, 1, 10)).unwrap();
    let retiro = Tx::Retiro {
        de: id(1),
        destino: Hash48([1; 48]),
        monto: 10,
        tarifa: 0,
        nonce: 0,
    };
    e.aplicar(&firma(retiro, 1)).unwrap();
    assert_eq!(e.cuenta(&id(1)), Cuenta { saldo: 0, nonce: 1 });
    assert_ne!(e.raiz(), vacio);
}

#[test]
fn lotes_encadenados_y_su_verificacion() {
    let mut fed = estado();
    let mut verificador = estado();
    let l0 = Lote::armar(&mut fed, None, vec![deposito(1, 1, 1_000)]).unwrap();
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
    let l1 = Lote::armar(&mut fed, Some(&l0.encabezado), txs).unwrap();
    assert_eq!(l0.encabezado.numero, 0);
    assert_eq!(l0.encabezado.anterior, [0; 32]);
    assert_eq!(l1.encabezado.numero, 1);
    assert_eq!(l1.encabezado.anterior, l0.encabezado.raiz());
    assert_eq!(l1.retiros, vec![(Hash48([0xD5; 48]), 50)]);
    assert_eq!(l1.encabezado.raiz_estado, fed.raiz());
    l0.verificar(&mut verificador, None).unwrap();
    l1.verificar(&mut verificador, Some(&l0.encabezado))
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
        Lote::armar(&mut e, None, txs),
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
    let l0 = Lote::armar(&mut fed, None, vec![deposito(1, 1, 1_000)]).unwrap();
    let base = {
        let mut v = estado();
        l0.verificar(&mut v, None).unwrap();
        v
    };
    let bueno = Lote::armar(
        &mut fed.clone(),
        Some(&l0.encabezado),
        vec![
            firma(pago(1, 2, 300, 0, 0), 1),
            firma(pago(1, 3, 200, 0, 1), 1),
        ],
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
            lote.verificar(&mut v, Some(&l0.encabezado)),
            Err(error),
            "{nombre}"
        );
        assert_eq!(v, base, "{nombre}: cambió el estado");
    }
    // Y el bueno, sí.
    let mut v = base.clone();
    bueno.verificar(&mut v, Some(&l0.encabezado)).unwrap();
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
    e.aplicar(&deposito(2, 2, TOPE)).unwrap();
    let antes = e.clone();
    assert_eq!(
        e.aplicar(&firma(pago(1, 2, 1, 1, 0), 1)),
        Err(TxError::Fondos)
    );
    assert_eq!(e, antes);
}
