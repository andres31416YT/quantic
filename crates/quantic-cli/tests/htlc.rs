//! `quantic-cli htlc` con el binario real y **sin nodo**: `secreto`, `llave` y
//! `extraer-preimagen --hex`. El resto (crear, cobrar, reembolsar contra un nodo) se prueba de
//! punta a punta en `quantic-node/tests/cartera_regtest.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use quantic_cli::htlc;
use quantic_consensus::ChainParams;
use quantic_wallet::Wallet;

/// Frase de PRUEBA (vector público de BIP-39): nunca con fondos reales.
const FRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon art";

fn carpeta(nombre: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("quantic-cli-htlc-{}-{nombre}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Corre `quantic-cli --network regtest htlc …` con un nodo que no existe (no debe usarlo).
fn htlc_cli(args: &[&str]) -> (Output, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_quantic-cli"))
        .env("QUANTIC_MNEMONIC", FRASE)
        .args([
            "--network",
            "regtest",
            "--rpc",
            "http://127.0.0.1:1",
            "htlc",
        ])
        .args(args)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    (o, out, err)
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// `secreto`: archivo nuevo 0600 con 32 bytes en hex y su SHA-256 en la salida; no pisa un
/// archivo.
#[cfg(unix)]
#[test]
fn secreto_nuevo_y_su_hash() {
    let d = carpeta("secreto");
    let f = d.join("pre");
    let (o, out, err) = htlc_cli(&["secreto", "--archivo", s(&f)]);
    assert!(o.status.success(), "{err}");
    let pre = htlc::preimagen(&std::fs::read_to_string(&f).unwrap()).unwrap();
    assert_eq!(
        out.trim(),
        format!(
            "hash_sha256: {}",
            hex::encode(quantic_crypto::hash::sha256(&pre))
        )
    );
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(&f).unwrap().permissions().mode();
        assert_eq!(m & 0o777, 0o600);
    }
    let (o, _, _) = htlc_cli(&["secreto", "--archivo", s(&f)]);
    assert!(!o.status.success());
    assert_eq!(
        htlc::preimagen(&std::fs::read_to_string(&f).unwrap()).unwrap(),
        pre
    );
}

/// `llave`: el hash de la llave de política de la cuenta, rama e índice pedidos.
#[test]
fn llave_de_la_cartera() {
    let p = ChainParams::regtest();
    let w = Wallet::from_mnemonic(FRASE, "").unwrap();
    for (rama, extra) in [(false, vec![]), (true, vec!["--rama-cambio"])] {
        let mut a = vec![
            "llave",
            "--indice",
            "7",
            "--cuenta",
            "2",
            "--frase-del-entorno-para-pruebas",
        ];
        a.extend(extra);
        let (o, out, err) = htlc_cli(&a);
        assert!(o.status.success(), "{err}");
        let k = htlc::llave_de_cartera(&w, &p, 2, rama, 7).unwrap();
        assert_eq!(out.trim(), htlc::llave(&k.hybrid.public()));
    }
}

/// Fuera de Unix no se pueden exigir permisos 0600: `secreto` se niega sin escribir nada.
#[cfg(not(unix))]
#[test]
fn secreto_solo_en_unix() {
    let d = carpeta("secreto-win");
    let f = d.join("pre");
    let (o, out, err) = htlc_cli(&["secreto", "--archivo", s(&f)]);
    assert!(!o.status.success());
    assert!(out.is_empty(), "{out}");
    assert!(err.contains("solo está disponible en Unix"), "{err}");
    assert!(!f.exists());
}

/// `extraer-preimagen --hex`: de la tx de cobro saca la preimagen a un archivo nuevo; de una tx
/// de reembolso, o con un archivo de HTLC alterado, falla sin escribir nada.
#[cfg(unix)]
#[test]
fn extraer_preimagen_sin_nodo() {
    use quantic_cli::htlc::{Htlc, Rama};
    use quantic_primitives::{Encodable, Hash48, OutPoint};
    let p = ChainParams::regtest();
    let d = carpeta("extraer");
    let w = Wallet::from_mnemonic(FRASE, "").unwrap();
    let kr = htlc::llave_de_cartera(&w, &p, 1, false, 0).unwrap();
    let ke = htlc::llave_de_cartera(&w, &p, 1, false, 1).unwrap();
    let pre = [0x5au8; 32];
    let h = Htlc::new(
        &hex::encode(quantic_crypto::hash::sha256(&pre)),
        900,
        &htlc::llave(&kr.hybrid.public()),
        &htlc::llave(&ke.hybrid.public()),
    )
    .unwrap();
    let f = d.join("htlc.json");
    std::fs::write(&f, h.to_json(&p).unwrap().to_string()).unwrap();
    let prev = OutPoint {
        txid: Hash48([4; 48]),
        vout: 0,
    };
    let cobro = h
        .gastar(
            &Rama::Cobro(pre),
            prev,
            1_000_000,
            Hash48([9; 48]),
            1,
            &kr.hybrid,
        )
        .unwrap();
    let reemb = h
        .gastar(
            &Rama::Reembolso,
            prev,
            1_000_000,
            Hash48([9; 48]),
            1,
            &ke.hybrid,
        )
        .unwrap();

    let sal = d.join("pre");
    let hx = hex::encode(cobro.to_bytes());
    let (o, _, err) = htlc_cli(&[
        "extraer-preimagen",
        s(&f),
        "--hex",
        &hx,
        "--salida",
        s(&sal),
    ]);
    assert!(o.status.success(), "{err}");
    assert_eq!(
        htlc::preimagen(&std::fs::read_to_string(&sal).unwrap()).unwrap(),
        pre
    );

    let sal2 = d.join("pre2");
    let hx = hex::encode(reemb.to_bytes());
    let (o, _, err) = htlc_cli(&[
        "extraer-preimagen",
        s(&f),
        "--hex",
        &hx,
        "--salida",
        s(&sal2),
    ]);
    assert!(!o.status.success());
    assert!(err.contains("no cobra"), "{err}");
    assert!(!sal2.exists());

    // Archivo alterado: otro vencimiento con la misma dirección.
    let mut v = h.to_json(&p).unwrap();
    v["vence"] = serde_json::json!(901);
    let f2 = d.join("alterado.json");
    std::fs::write(&f2, v.to_string()).unwrap();
    let hx = hex::encode(cobro.to_bytes());
    let (o, _, err) = htlc_cli(&[
        "extraer-preimagen",
        s(&f2),
        "--hex",
        &hx,
        "--salida",
        s(&sal2),
    ]);
    assert!(!o.status.success());
    assert!(err.contains("no corresponde"), "{err}");
    assert!(!sal2.exists());
}
