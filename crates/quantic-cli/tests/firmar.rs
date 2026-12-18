//! `quantic-cli firmar` con el binario real y **sin nodo**: QPSBT de prueba armados aquí, con
//! tx anteriores inventadas (no hay red: el firmante solo comprueba que todo cuadre). Las
//! firmas se verifican con las reglas de consenso.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

use quantic_consensus::ChainParams;
use quantic_crypto::ids;
use quantic_primitives::{Amount, Decodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_wallet::{
    Wallet, WalletPath, address,
    builder::commitment,
    qpsbt::{Qpsbt, QpsbtInput},
};

/// Frase de PRUEBA (vector público de BIP-39): nunca con fondos reales.
const FRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon art";
const QTIC: u64 = 100_000_000;

fn compromiso(change: bool, i: u32) -> Hash48 {
    let p = ChainParams::regtest();
    let path = if change {
        WalletPath::change(p.bip44_coin_type, 0, i)
    } else {
        WalletPath::receive(p.bip44_coin_type, 0, i)
    }
    .unwrap();
    let k = Wallet::from_mnemonic(FRASE, "")
        .unwrap()
        .keys(&path, p.recovery_params)
        .unwrap();
    commitment(&k)
}

/// Tx anterior inventada que paga `value` a `c` en la salida 1.
fn prev(value: u64, c: Hash48, sal: u8) -> Transaction {
    Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint {
                txid: Hash48([sal; 48]),
                vout: 0,
            },
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![
            TxOut::pay(Amount(1), Hash48([9; 48])),
            TxOut::pay(Amount(value), c),
        ],
        lock_time: 0,
        extensions: Vec::new(),
    }
}

/// QPSBT: gasta la dirección de recepción 3 (sin ruta: se busca) y la de cambio 1 (con ruta);
/// paga 7 QTIC afuera y el resto menos `tarifa` al cambio 2.
fn qpsbt(tarifa: u64) -> Qpsbt {
    qpsbt_desde(tarifa, 3)
}

/// Como [`qpsbt`], con la primera entrada en la dirección de recepción `i`.
fn qpsbt_desde(tarifa: u64, i: u32) -> Qpsbt {
    let p = ChainParams::regtest();
    let (c3, c1) = (compromiso(false, i), compromiso(true, 1));
    let (p1, p2) = (prev(5 * QTIC, c3, 1), prev(4 * QTIC, c1, 2));
    let tx = Transaction {
        version: 1,
        inputs: [&p1, &p2]
            .iter()
            .map(|t| TxIn {
                prevout: OutPoint {
                    txid: ids::txid(t),
                    vout: 1,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            })
            .collect(),
        outputs: vec![
            TxOut::pay(Amount(7 * QTIC), Hash48([0x77; 48])),
            TxOut::pay(Amount(2 * QTIC - tarifa), compromiso(true, 2)),
        ],
        lock_time: 0,
        extensions: Vec::new(),
    };
    Qpsbt {
        magic: p.magic,
        tx,
        inputs: vec![
            QpsbtInput {
                value: 5 * QTIC,
                commitment: c3,
                prev_tx: p1,
                leaf: None,
                path: None,
            },
            QpsbtInput {
                value: 4 * QTIC,
                commitment: c1,
                prev_tx: p2,
                leaf: None,
                path: Some((0, 1, 1)),
            },
        ],
    }
}

fn dir(nombre: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "quantic-cli-firmar-{nombre}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Corre `firmar` con la frase del entorno (solo pruebas) y `respuesta` en stdin.
fn firmar(archivo: &PathBuf, extra: &[&str], respuesta: &str) -> (Output, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_quantic-cli"));
    c.env("QUANTIC_MNEMONIC", FRASE)
        // Un nodo que no existe: `firmar` no debe intentar conectarse.
        .args([
            "--network",
            "regtest",
            "--rpc",
            "http://127.0.0.1:1",
            "firmar",
        ])
        .arg(archivo)
        .arg("--frase-del-entorno-para-pruebas")
        .args(extra)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut ch = c.spawn().unwrap();
    // Si se niega antes de preguntar, stdin ya puede estar cerrado.
    let _ = ch.stdin.take().unwrap().write_all(respuesta.as_bytes());
    let o = ch.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert!(
        !out.contains("abandon") && !err.contains("abandon"),
        "la frase no se muestra"
    );
    (o, out, err)
}

#[test]
fn firma_sin_red_y_las_firmas_valen() {
    let d = dir("ok");
    let q = qpsbt(30_000);
    let f = d.join("pago.qpsbt");
    std::fs::write(&f, format!("{}\n", q.to_hex())).unwrap();
    let (o, out, err) = firmar(&f, &[], "si\n");
    assert!(o.status.success(), "{err}");
    // El resumen sale antes de firmar: tarifa total, vbytes, tamaño y cambio propio.
    let vs = q.vsize_estimada();
    assert!(err.contains("0.00030000 QTIC"), "{err}");
    assert!(err.contains(&format!("× {vs} vB")), "{err}");
    assert!(
        err.contains(&format!("{} bytes", q.size_estimada())),
        "{err}"
    );
    assert!(err.contains("(cambio: de esta cartera)"), "{err}");
    let fuera = address::encode("rqt", &Hash48([0x77; 48])).unwrap();
    assert!(err.contains(&fuera), "{err}");
    // La tx firmada: la del QPSBT con testigos válidos según el consenso.
    let tx = Transaction::from_bytes(&hex::decode(&out).unwrap()).unwrap();
    assert_eq!(ids::txid(&tx), ids::txid(&q.tx));
    assert_eq!(tx.vsize(), vs);
    for i in 0..tx.inputs.len() {
        quantic_script::verify::verify_input(&tx, i, &q.spent(), Default::default()).unwrap();
    }
    // Con --salida, a un archivo nuevo; si ya existe, no se pisa.
    let s = d.join("firmada.hex");
    let (o, out, err) = firmar(&f, &["--salida", s.to_str().unwrap()], "si\n");
    assert!(o.status.success(), "{err}");
    assert!(out.is_empty());
    assert!(std::fs::read_to_string(&s).unwrap().trim().len() > 1_000);
    let (o, _, err) = firmar(&f, &["--salida", s.to_str().unwrap()], "si\n");
    assert!(!o.status.success());
    assert!(err.contains("ya existe"), "{err}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn sin_si_no_firma() {
    let d = dir("no");
    let f = d.join("pago.qpsbt");
    std::fs::write(&f, qpsbt(30_000).to_hex()).unwrap();
    let (o, out, err) = firmar(&f, &[], "no\n");
    assert!(!o.status.success());
    assert!(out.is_empty());
    assert!(err.contains("cancelado"), "{err}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Un valor de entrada falso se rechaza antes de mostrar nada ni pedir confirmación, haya o no
/// una tx anterior inventada que lo respalde.
#[test]
fn valor_de_entrada_falso_se_rechaza() {
    let d = dir("falso");
    let mut q = qpsbt(30_000);
    q.inputs[0].value += QTIC;
    let f = d.join("a.qpsbt");
    std::fs::write(&f, q.to_hex()).unwrap();
    let (o, out, err) = firmar(&f, &[], "si\n");
    assert!(!o.status.success());
    assert!(out.is_empty());
    assert!(err.contains("valor o compromiso falsos"), "{err}");
    assert!(!err.contains("¿Firmar?"), "{err}");
    q.inputs[0].prev_tx.outputs[1].value.0 += QTIC;
    let f = d.join("b.qpsbt");
    std::fs::write(&f, q.to_hex()).unwrap();
    let (o, _, err) = firmar(&f, &[], "si\n");
    assert!(!o.status.success());
    assert!(err.contains("otro txid"), "{err}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn otras_negativas() {
    let d = dir("otras");
    // Tarifa absurda (más de 1000 quanta/vB): no se firma sin subir --tarifa-maxima.
    let q = qpsbt(QTIC);
    let f = d.join("cara.qpsbt");
    std::fs::write(&f, q.to_hex()).unwrap();
    let (o, _, err) = firmar(&f, &[], "si\n");
    assert!(!o.status.success());
    assert!(err.contains("--tarifa-maxima"), "{err}");
    let (o, _, err) = firmar(&f, &["--tarifa-maxima", "1000000"], "si\n");
    assert!(o.status.success(), "{err}");
    // Ruta que no corresponde a la entrada.
    let mut q = qpsbt(30_000);
    q.inputs[1].path = Some((0, 1, 5));
    let f = d.join("ruta.qpsbt");
    std::fs::write(&f, q.to_hex()).unwrap();
    let (o, _, err) = firmar(&f, &[], "si\n");
    assert!(!o.status.success());
    assert!(err.contains("no es la que gasta"), "{err}");
    // Entrada sin ruta en la dirección 45: con --buscar 40 no se encuentra; por defecto
    // (1000) sí, derivando de a 20.
    let q = qpsbt_desde(30_000, 45);
    let f = d.join("lejana.qpsbt");
    std::fs::write(&f, q.to_hex()).unwrap();
    let (o, _, err) = firmar(&f, &["--buscar", "40"], "si\n");
    assert!(!o.status.success());
    assert!(err.contains("no es de esta cartera"), "{err}");
    let (o, _, err) = firmar(&f, &[], "si\n");
    assert!(o.status.success(), "{err}");
    // QPSBT de otra red.
    let mut q = qpsbt(30_000);
    q.magic = ChainParams::testnet().magic;
    let f = d.join("red.qpsbt");
    std::fs::write(&f, q.to_hex()).unwrap();
    let (o, _, err) = firmar(&f, &[], "si\n");
    assert!(!o.status.success());
    assert!(err.contains("otra red"), "{err}");
    // Algo que no es un QPSBT.
    let f = d.join("basura.qpsbt");
    std::fs::write(&f, "00ff").unwrap();
    let (o, _, err) = firmar(&f, &[], "si\n");
    assert!(!o.status.success());
    assert!(err.contains("no es un QPSBT"), "{err}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Las extensiones no se muestran antes de firmar: un QPSBT con versión 2 (aunque traiga el
/// compromiso L2 estándar) o con extensiones no se firma.
#[test]
fn version_2_o_extensiones_no_se_firman() {
    let d = dir("version2");
    let casos: [(&str, u32, Vec<quantic_primitives::Extension>); 3] = [
        (
            "compromiso",
            2,
            vec![quantic_primitives::Extension::compromiso_l2([7; 32])],
        ),
        ("v2", 2, vec![]),
        ("v3", 3, vec![]),
    ];
    for (nombre, version, ext) in casos {
        let mut q = qpsbt(30_000);
        q.tx.version = version;
        q.tx.extensions = ext;
        let f = d.join(format!("{nombre}.qpsbt"));
        std::fs::write(&f, q.to_hex()).unwrap();
        let (o, out, err) = firmar(&f, &[], "si\n");
        assert!(!o.status.success(), "{nombre}");
        assert!(out.is_empty(), "{nombre}");
        assert!(
            err.contains("solo se firman tx de versión 1"),
            "{nombre}: {err}"
        );
        assert!(!err.contains("¿Firmar?"), "{nombre}: {err}");
    }
    let _ = std::fs::remove_dir_all(&d);
}
