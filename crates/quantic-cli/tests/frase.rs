//! De dónde lee `quantic-cli` la frase y la contraseña BIP-39, con el binario real. Se usa
//! `address`, que no necesita nodo: ninguna prueba arranca una red.
//!
//! No se prueba el pedido sin eco en la terminal: sin terminal falla (eso cubre la CI), pero en
//! la terminal de quien corre las pruebas se quedaría esperando la frase.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

#[cfg(unix)]
use std::path::PathBuf;
use std::process::{Command, Output};

use quantic_consensus::ChainParams;
use quantic_wallet::{Wallet, WalletPath, address, builder::commitment};

/// Frase de PRUEBA (vector público de BIP-39): nunca con fondos reales.
const FRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon art";

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_quantic-cli"));
    c.env_remove("QUANTIC_MNEMONIC")
        // Sin consultar al nodo: estas pruebas no dependen de que haya uno corriendo.
        .args(["--network", "regtest", "address", "--sin-nodo"]);
    c
}

/// Dirección de recepción 0 de regtest con esta frase y contraseña.
fn esperada(contrasena: &str) -> String {
    let p = ChainParams::regtest();
    let k = Wallet::from_mnemonic(FRASE, contrasena)
        .unwrap()
        .keys(
            &WalletPath::receive(p.bip44_coin_type, 0, 0).unwrap(),
            p.recovery_params,
        )
        .unwrap();
    address::encode(p.hrp, &commitment(&k)).unwrap()
}

fn texto(o: &Output) -> (String, String) {
    let out = String::from_utf8_lossy(&o.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    // Ninguna salida muestra la frase, ni una parte.
    assert!(
        !out.contains("abandon") && !err.contains("abandon"),
        "{out}\n{err}"
    );
    (out, err)
}

#[cfg(unix)]
fn archivo(nombre: &str, contenido: &str, modo: u32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("quantic-cli-frase-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(nombre);
    let _ = std::fs::remove_file(&p);
    std::fs::write(&p, contenido).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(modo)).unwrap();
    p
}

#[cfg(unix)]
#[test]
fn frase_de_un_archivo_0600() {
    let f = archivo("frase", &format!("{FRASE}\n"), 0o600);
    let o = cli().arg("--frase-archivo").arg(&f).output().unwrap();
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    assert_eq!(out, esperada(""));
}

#[cfg(unix)]
#[test]
fn archivo_con_otros_permisos_se_niega() {
    for modo in [0o644, 0o640, 0o604] {
        let f = archivo(&format!("frase{modo:o}"), FRASE, modo);
        let o = cli().arg("--frase-archivo").arg(&f).output().unwrap();
        let (out, err) = texto(&o);
        assert!(!o.status.success());
        assert!(out.is_empty(), "{out}");
        assert!(err.contains("se exige 0600"), "{err}");
    }
}

#[cfg(unix)]
#[test]
fn contrasena_bip39_de_un_archivo() {
    let f = archivo("frase-c", FRASE, 0o600);
    let c = archivo("contrasena", "TREZOR\n", 0o600);
    let o = cli()
        .arg("--frase-archivo")
        .arg(&f)
        .arg("--contrasena-archivo")
        .arg(&c)
        .output()
        .unwrap();
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    assert_eq!(out, esperada("TREZOR"));
    assert_ne!(out, esperada(""));
    // La contraseña también exige 0600.
    let c = archivo("contrasena-644", "TREZOR", 0o644);
    let o = cli()
        .arg("--frase-archivo")
        .arg(&f)
        .arg("--contrasena-archivo")
        .arg(&c)
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(texto(&o).1.contains("se exige 0600"));
}

/// `QUANTIC_MNEMONIC` sin el flag no se usa: se avisa y se pide la frase de otro lado.
#[cfg(unix)]
#[test]
fn entorno_sin_flag_se_ignora() {
    let f = archivo("frase-e", FRASE, 0o600);
    let otra = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                zoo zoo zoo vote";
    let o = cli()
        .env("QUANTIC_MNEMONIC", otra)
        .arg("--frase-archivo")
        .arg(&f)
        .output()
        .unwrap();
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    assert_eq!(out, esperada(""));
    assert!(
        err.contains("QUANTIC_MNEMONIC está definida pero se ignora"),
        "{err}"
    );
}

/// Con el flag de pruebas se usa `QUANTIC_MNEMONIC`, con aviso.
#[test]
fn entorno_con_el_flag_de_pruebas_y_aviso() {
    let o = cli()
        .env("QUANTIC_MNEMONIC", FRASE)
        .arg("--frase-del-entorno-para-pruebas")
        .output()
        .unwrap();
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    assert_eq!(out, esperada(""));
    assert!(
        err.contains("AVISO: la frase se lee de QUANTIC_MNEMONIC"),
        "{err}"
    );
    // Sin la variable, falla en vez de pedirla.
    let o = cli()
        .arg("--frase-del-entorno-para-pruebas")
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(texto(&o).1.contains("no está definida"));
}

#[test]
fn fuentes_incompatibles() {
    let o = cli()
        .args(["--frase-archivo", "x", "--frase-del-entorno-para-pruebas"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    let o = cli()
        .args(["--contrasena", "--contrasena-archivo", "x"])
        .output()
        .unwrap();
    assert!(!o.status.success());
}

#[cfg(not(unix))]
#[test]
fn archivo_no_disponible_fuera_de_unix() {
    let o = cli()
        .args(["--frase-archivo", "frase.txt"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(texto(&o).1.contains("solo está disponible en Unix"));
}

/// `address --listar N --exportar archivo`: JSON sin secretos con las direcciones de una rama,
/// en un archivo nuevo (0600 en Unix), sin consultar al nodo.
#[test]
fn exportar_direcciones() {
    let dir = std::env::temp_dir().join(format!("quantic-cli-exportar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("dirs.json");
    let exportar = |extra: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_quantic-cli"));
        c.env("QUANTIC_MNEMONIC", FRASE)
            // Un nodo que no existe: exportar no lo consulta.
            .args([
                "--network",
                "regtest",
                "--rpc",
                "http://127.0.0.1:1",
                "address",
            ])
            .args([
                "--frase-del-entorno-para-pruebas",
                "--listar",
                "3",
                "--index",
                "5",
            ])
            .arg("--exportar")
            .arg(&f)
            .args(extra);
        c.output().unwrap()
    };
    let o = exportar(&[]);
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    assert!(out.is_empty());
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
    assert_eq!(doc["network"], "regtest");
    assert_eq!(doc["quantic_direcciones"], 1);
    let p = ChainParams::regtest();
    let w = Wallet::from_mnemonic(FRASE, "").unwrap();
    let lista = doc["addresses"].as_array().unwrap();
    assert_eq!(lista.len(), 3);
    for (i, x) in lista.iter().enumerate() {
        let idx = 5 + i as u32;
        let k = w
            .keys(
                &WalletPath::receive(p.bip44_coin_type, 0, idx).unwrap(),
                p.recovery_params,
            )
            .unwrap();
        assert_eq!(x["index"], idx);
        assert_eq!(x["change"], 0);
        assert_eq!(
            x["address"],
            address::encode(p.hrp, &commitment(&k)).unwrap()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        assert_eq!(m, 0o600);
    }
    // No pisa un archivo que existe.
    let o = exportar(&[]);
    let (_, err) = texto(&o);
    assert!(!o.status.success());
    assert!(err.contains("ya existe"), "{err}");
    // Rama de cambio.
    std::fs::remove_file(&f).unwrap();
    let o = exportar(&["--rama-cambio"]);
    assert!(o.status.success());
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
    assert_eq!(doc["change"], 1);
    let k = w
        .keys(
            &WalletPath::change(p.bip44_coin_type, 0, 5).unwrap(),
            p.recovery_params,
        )
        .unwrap();
    assert_eq!(
        doc["addresses"][0]["address"],
        address::encode(p.hrp, &commitment(&k)).unwrap()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
