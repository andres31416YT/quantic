//! Protecciones de uso de `quantic-cli`, con el binario real y sin arrancar ninguna red:
//! `new-wallet` no escribe la frase en una salida redirigida, el token RPC no se acepta como
//! argumento ni del entorno, un RPC que no es local se rechaza salvo con un flag explícito, y
//! `address` dice si consultó al nodo.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    path::PathBuf,
    process::{Command, Output},
};

#[cfg(unix)]
use quantic_consensus::ChainParams;
#[cfg(unix)]
use quantic_wallet::{Wallet, WalletPath, address, builder::commitment};

/// Frase de PRUEBA (vector público de BIP-39): nunca con fondos reales.
#[cfg(unix)]
const FRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon art";

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_quantic-cli"));
    c.env_remove("QUANTIC_MNEMONIC")
        .env_remove("QUANTIC_RPC_TOKEN");
    c
}

fn texto(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).to_string(),
        String::from_utf8_lossy(&o.stderr).to_string(),
    )
}

/// Carpeta propia de cada prueba (se corren en paralelo).
fn carpeta(nombre: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("quantic-cli-prot-{}-{nombre}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Nodo falso en 127.0.0.1 que contesta 401 a una petición y devuelve lo que recibió. Así las
/// pruebas no dependen de cómo falla una conexión a un puerto cerrado.
#[cfg(unix)]
fn nodo_falso() -> (u16, std::thread::JoinHandle<String>) {
    use std::io::{BufRead, BufReader, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut cabeceras = String::new();
        loop {
            let mut linea = String::new();
            if r.read_line(&mut linea).unwrap() == 0 || linea == "\r\n" {
                break;
            }
            cabeceras.push_str(&linea);
        }
        s.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
        cabeceras
    });
    (port, h)
}

#[cfg(unix)]
fn archivo(dir: &std::path::Path, nombre: &str, contenido: &str, modo: u32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(nombre);
    std::fs::write(&p, contenido).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(modo)).unwrap();
    p
}

/// La salida de las pruebas es una tubería: `new-wallet` se niega y no muestra nada.
#[test]
fn new_wallet_no_escribe_en_una_salida_redirigida() {
    let o = cli().arg("new-wallet").output().unwrap();
    let (out, err) = texto(&o);
    assert!(!o.status.success());
    assert!(out.is_empty(), "{out}");
    assert!(
        err.contains("salida redirigida") && err.contains("--archivo"),
        "{err}"
    );
}

#[cfg(unix)]
#[test]
fn new_wallet_a_un_archivo_nuevo_0600() {
    use std::os::unix::fs::PermissionsExt;
    let d = carpeta("nueva");
    let p = d.join("frase");
    let o = cli()
        .arg("new-wallet")
        .arg("--archivo")
        .arg(&p)
        .output()
        .unwrap();
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    let frase = std::fs::read_to_string(&p).unwrap();
    assert_eq!(
        std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let palabras: Vec<&str> = frase.split_whitespace().collect();
    assert_eq!(palabras.len(), 24);
    Wallet::from_mnemonic(&frase, "").unwrap();
    // Ninguna palabra sale por pantalla.
    assert!(out.is_empty(), "{out}");
    assert!(err.contains("0600") && err.contains("shred"), "{err}");
    for w in &palabras {
        assert!(
            !err.split_whitespace().any(|e| e == *w),
            "«{w}» en stderr: {err}"
        );
    }
    // No pisa un archivo que ya existe.
    let o = cli()
        .arg("new-wallet")
        .arg("--archivo")
        .arg(&p)
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert_eq!(std::fs::read_to_string(&p).unwrap(), frase);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn el_token_no_va_en_los_argumentos() {
    let o = cli()
        .args([
            "--network",
            "regtest",
            "--token",
            "SECRETO-DE-PRUEBA",
            "rpc",
            "getblockcount",
        ])
        .output()
        .unwrap();
    let (out, err) = texto(&o);
    assert!(!o.status.success());
    assert!(err.contains("--token"), "{err}");
    assert!(!out.contains("SECRETO-DE-PRUEBA"));
}

#[test]
fn quantic_rpc_token_se_ignora_con_aviso() {
    let d = carpeta("entorno");
    let o = cli()
        .env("QUANTIC_RPC_TOKEN", "SECRETO-DE-PRUEBA")
        .args(["--network", "regtest", "--datadir"])
        .arg(&d)
        .args(["rpc", "getblockcount"])
        .output()
        .unwrap();
    let (out, err) = texto(&o);
    assert!(!o.status.success());
    // Se ignora: se busca la cookie (que no está) en vez de usar el entorno.
    assert!(err.contains("QUANTIC_RPC_TOKEN se ignora"), "{err}");
    assert!(err.contains("cookie"), "{err}");
    assert!(
        !out.contains("SECRETO") && !err.contains("SECRETO-DE-PRUEBA"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn rpc_remoto_sin_el_flag_se_rechaza() {
    for url in [
        "http://192.0.2.1:29734",
        "http://nodo.example:29734",
        "https://127.0.0.1:1",
    ] {
        let o = cli()
            .args([
                "--network",
                "regtest",
                "--rpc",
                url,
                "--pedir-token",
                "rpc",
                "getblockcount",
            ])
            .output()
            .unwrap();
        let (_, err) = texto(&o);
        assert!(!o.status.success(), "{url}");
        // Se rechaza antes de pedir el token (no hay terminal: pedirlo daría otro error).
        assert!(!err.contains("sin eco"), "{url}: {err}");
        assert!(err.contains("--rpc"), "{url}: {err}");
    }
}

/// Con el flag se conecta (y avisa). 0.0.0.0 no es loopback para el cliente, pero en Unix una
/// conexión a 0.0.0.0 llega a esta máquina: al nodo falso. No sale nada a la red.
#[cfg(unix)]
#[test]
fn rpc_remoto_con_el_flag_avisa_que_va_sin_cifrar() {
    let d = carpeta("remoto");
    let t = archivo(&d, "token", "SECRETO-DE-PRUEBA\n", 0o600);
    let (port, nodo) = nodo_falso();
    let o = cli()
        .args(["--network", "regtest", "--rpc-remoto-sin-cifrar", "--rpc"])
        .arg(format!("http://0.0.0.0:{port}"))
        .arg("--token-archivo")
        .arg(&t)
        .args(["rpc", "getblockcount"])
        .output()
        .unwrap();
    let (_, err) = texto(&o);
    assert!(!o.status.success());
    assert!(err.contains("SIN CIFRAR"), "{err}");
    assert!(err.contains("token RPC rechazado"), "{err}");
    assert!(!err.contains("SECRETO-DE-PRUEBA"), "{err}");
    assert!(nodo.join().unwrap().contains("Bearer SECRETO-DE-PRUEBA"));
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
#[test]
fn token_de_un_archivo_solo_con_permisos_privados() {
    let d = carpeta("token");
    let abierto = archivo(&d, "abierto", "SECRETO-DE-PRUEBA\n", 0o644);
    let o = cli()
        .args(["--network", "regtest", "--rpc", "http://127.0.0.1:9"])
        .arg("--token-archivo")
        .arg(&abierto)
        .args(["rpc", "getblockcount"])
        .output()
        .unwrap();
    let (_, err) = texto(&o);
    assert!(!o.status.success());
    assert!(err.contains("0644") && err.contains("0600"), "{err}");
    // Con 0600 se lee, sin el salto de línea, y se manda como «Bearer»; sin aviso de remoto.
    let privado = archivo(&d, "privado", "SECRETO-DE-PRUEBA\n", 0o600);
    let (port, nodo) = nodo_falso();
    let o = cli()
        .args(["--network", "regtest", "--rpc"])
        .arg(format!("http://127.0.0.1:{port}"))
        .arg("--token-archivo")
        .arg(&privado)
        .args(["rpc", "getblockcount"])
        .output()
        .unwrap();
    let (_, err) = texto(&o);
    assert!(!o.status.success());
    assert!(
        err.contains("token RPC rechazado") && !err.contains("SIN CIFRAR"),
        "{err}"
    );
    assert!(!err.contains("SECRETO-DE-PRUEBA"), "{err}");
    assert!(
        nodo.join()
            .unwrap()
            .contains("authorization: Bearer SECRETO-DE-PRUEBA\r\n")
    );
    let _ = std::fs::remove_dir_all(&d);
}

#[cfg(unix)]
fn esperada(i: u32) -> String {
    let p = ChainParams::regtest();
    let k = Wallet::from_mnemonic(FRASE, "")
        .unwrap()
        .keys(
            &WalletPath::receive(p.bip44_coin_type, 0, i).unwrap(),
            p.recovery_params,
        )
        .unwrap();
    address::encode(p.hrp, &commitment(&k)).unwrap()
}

#[cfg(unix)]
#[test]
fn address_dice_si_consulto_al_nodo() {
    let d = carpeta("address");
    let f = archivo(&d, "frase", FRASE, 0o600);
    let base = || {
        let mut c = cli();
        c.args(["--network", "regtest", "--datadir"])
            .arg(&d)
            .args(["address", "--frase-archivo"])
            .arg(&f);
        c
    };
    // Sin nodo (no hay cookie en la carpeta): lo dice y da la dirección igual.
    let o = base().output().unwrap();
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    assert_eq!(out.trim(), esperada(0));
    assert!(err.contains("no se pudo consultar al nodo"), "{err}");
    // --listar: índice, dirección y estado, una por línea.
    let o = base()
        .args(["--index", "5", "--listar", "3", "--sin-nodo"])
        .output()
        .unwrap();
    let (out, err) = texto(&o);
    assert!(o.status.success(), "{err}");
    assert!(!err.contains("consultar al nodo"), "{err}");
    let lineas: Vec<&str> = out.lines().collect();
    assert_eq!(lineas.len(), 3, "{out}");
    for (n, l) in lineas.iter().enumerate() {
        let i = 5 + u32::try_from(n).unwrap();
        assert_eq!(*l, format!("{i:>5}  {}  sin consultar", esperada(i)));
    }
    for n in ["0", "1001"] {
        let o = base().args(["--listar", n, "--sin-nodo"]).output().unwrap();
        assert!(!o.status.success(), "--listar {n}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// En testnet la cartera avisa por stderr que las monedas no valen nada; en mainnet y regtest, no.
/// stdout no cambia. Sin cookie no hay nodo al que conectarse.
#[test]
fn aviso_de_testnet_sin_valor() {
    let d = carpeta("aviso");
    for (red, esperado) in [("testnet", 1), ("mainnet", 0), ("regtest", 0)] {
        for orden in [
            &["rpc", "getblockchaininfo"][..],
            &["saldo", "--frase-del-entorno-para-pruebas"],
        ] {
            let o = cli()
                .args(["--network", red, "--datadir"])
                .arg(&d)
                .args(orden)
                .output()
                .unwrap();
            let (out, err) = texto(&o);
            assert!(!o.status.success(), "{red} {orden:?}");
            assert_eq!(
                err.matches(quantic_wallet::AVISO_TESTNET).count(),
                esperado,
                "{red} {orden:?}: {err}"
            );
            assert!(out.is_empty(), "{red} {orden:?}: {out}");
        }
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// También cuando la red sale de `--hrp`; la dirección sigue sola en stdout.
#[cfg(unix)]
#[test]
fn aviso_de_testnet_al_dar_una_direccion() {
    for (hrp, esperado) in [("tqt", 1), ("qt", 0), ("rqt", 0)] {
        let o = cli()
            .env("QUANTIC_MNEMONIC", FRASE)
            .args(["address", "--hrp", hrp, "--sin-nodo"])
            .arg("--frase-del-entorno-para-pruebas")
            .output()
            .unwrap();
        let (out, err) = texto(&o);
        assert!(o.status.success(), "{err}");
        assert_eq!(
            err.matches(quantic_wallet::AVISO_TESTNET).count(),
            esperado,
            "{hrp}: {err}"
        );
        assert!(out.starts_with(&format!("{hrp}1")), "{out}");
        assert_eq!(out.lines().count(), 1, "{out}");
    }
}
