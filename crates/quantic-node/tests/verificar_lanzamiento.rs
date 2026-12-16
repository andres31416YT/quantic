//! `quanticd --verificar-lanzamiento` solo lee e imprime: no crea la carpeta de datos, ni
//! siquiera si se podría, ni falla si no se puede.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{path::Path, process::Command};

fn quanticd(cfg: &Path, network: &str) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_quanticd"))
        .args(["--config"])
        .arg(cfg)
        .args(["--network", network, "--verificar-lanzamiento"])
        .output()
        .unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap() + &String::from_utf8_lossy(&out.stderr),
    )
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("quanticd-verif-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn write_cfg(dir: &Path, datadir: &Path) -> std::path::PathBuf {
    let cfg = dir.join("q.toml");
    // TOML literal ('…'): las barras invertidas de Windows no se interpretan.
    std::fs::write(&cfg, format!("datadir = '{}'\n", datadir.display())).unwrap();
    cfg
}

#[test]
fn no_crea_la_carpeta_de_datos() {
    let dir = tmp("datos");
    let datadir = dir.join("no-existe");
    let cfg = write_cfg(&dir, &datadir);
    let (code, out) = quanticd(&cfg, "testnet");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("✗ génesis definido"), "{out}");
    assert!(out.contains("NO está lista para lanzar."), "{out}");
    let (code, out) = quanticd(&cfg, "mainnet");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Lanzamiento de mainnet:"), "{out}");
    let (code, out) = quanticd(&cfg, "regtest");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Lista para lanzar."), "{out}");
    assert!(!datadir.exists(), "creó {}", datadir.display());
    // Solo quedó el TOML: nada de cookie, cadena, pares ni registros.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Carpeta sin permiso de escritura: el arranque normal fallaría al crear `datadir`; la
/// verificación no lo intenta.
#[cfg(unix)]
#[test]
fn no_escribe_ni_sin_permisos() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("ro");
    let ro = dir.join("solo-lectura");
    std::fs::create_dir(&ro).unwrap();
    let cfg = write_cfg(&dir, &ro.join("datos"));
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
    let (code, out) = quanticd(&cfg, "testnet");
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("NO está lista para lanzar."), "{out}");
    assert_eq!(std::fs::read_dir(&ro).unwrap().count(), 0);
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
