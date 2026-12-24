//! El núcleo de la cartera web contra su servidor y un `quanticd` regtest efímero: solo
//! 127.0.0.1, carpeta temporal, todo se apaga al terminar. Datos PRUEBA-NO-USAR. Aquí el núcleo
//! corre en nativo.
//!
//! Necesita `quanticd` y `quantic-cli` ya compilados (`cargo test --workspace` lo hace; si no,
//! `cargo build -p quantic-node -p quantic-cli`). Sin ellos falla: no se salta. Solo Unix: la
//! contraseña del RPC se lee de un archivo 0600.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use quantic_cartera_nucleo::{almacen::Secreto, sesion::Sesion};
use quantic_cli::{cartera::Nodo, rpc::Rpc};
use serde_json::{Value, json};

/// Frases de PRUEBA (vectores públicos de BIP-39): nunca con fondos reales.
const FRASE_1: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                       zoo zoo zoo zoo zoo vote";
const FRASE_2: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                       abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                       abandon abandon abandon abandon abandon art";
const CLAVE: &str = "PRUEBA-NO-USAR";

struct Proceso(Child);

impl Drop for Proceso {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Carpeta(PathBuf);

impl Drop for Carpeta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn carpeta(nombre: &str) -> Carpeta {
    let d = std::env::temp_dir().join(format!("cartera-web-{nombre}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Carpeta(d)
}

/// Puerto libre, elegido como en `crates/quantic-node/tests/cartera_regtest.rs`: por debajo del
/// rango efímero, con un contador por proceso. Con el puerto 0, el sistema podía dárselo a otra
/// conexión antes de que arrancara el nodo.
fn puerto() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SIGUIENTE: AtomicU32 = AtomicU32::new(0);
    let base = 20_000 + (std::process::id() % 200) * 40;
    loop {
        let n = SIGUIENTE.fetch_add(1, Ordering::SeqCst);
        let p = u16::try_from(base + n % 4_000).unwrap();
        // Ni los puertos de otra red (que el nodo rechaza).
        if [9733, 9734, 19733, 19734, 29733, 29734].contains(&p) {
            continue;
        }
        if TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
}

/// Intentos de arrancar el nodo con otros puertos si los elegidos estaban en uso.
const INTENTOS_PUERTO: usize = 20;

/// Si lo que escribió el nodo dice que no pudo escuchar porque el puerto estaba en uso (lo
/// mismo que `quantic_testkit::red::dice_puerto_ocupado`, en Linux, macOS y Windows).
fn puerto_ocupado(log: &str) -> bool {
    log.contains("Address already in use")
        || log.contains("os error 98")
        || log.contains("os error 48")
        || log.contains("os error 10048")
}

/// target/<perfil>/deps/regtest-… → target/<perfil>/<nombre>
fn binario(nombre: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let p = exe.parent().unwrap().parent().unwrap().join(nombre);
    assert!(p.exists(), "falta {}: compílelo antes", p.display());
    p
}

async fn esperar<F: Future<Output = bool>>(que: &str, mut ok: impl FnMut() -> F) {
    let t = Instant::now();
    while !ok().await {
        assert!(
            t.elapsed() < Duration::from_secs(60),
            "tiempo agotado: {que}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn sesion(red: &str, frase: &str, bip39: &str) -> anyhow::Result<Sesion> {
    Sesion::abrir(
        red,
        &Secreto {
            frase: frase.to_string().into(),
            bip39: bip39.to_string().into(),
        },
    )
}

fn recepcion(s: &Sesion, n: usize) -> Vec<String> {
    let c = s.cartera();
    let d = c.direcciones().iter().filter(|d| !d.change).take(n);
    d.map(|d| c.texto(d).unwrap()).collect()
}

/// Lo mismo que hace el worker: `POST /rpc` al servidor, sin acceso directo al nodo.
struct Web {
    http: reqwest::Client,
    url: String,
}

impl Web {
    async fn crudo(&self, cuerpo: &Value) -> (u16, Value) {
        let r = self.http.post(format!("{}/rpc", self.url));
        let r = r.json(cuerpo).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or_default())
    }
}

impl Nodo for Web {
    async fn call(&self, method: &str, params: Vec<Value>) -> anyhow::Result<Value> {
        let (codigo, mut v) = self
            .crudo(&json!({ "method": method, "params": params }))
            .await;
        anyhow::ensure!(codigo == 200, "{codigo}: {v}");
        match v["error"]["message"].as_str() {
            Some(m) => anyhow::bail!("{m}"),
            None => Ok(v["result"].take()),
        }
    }
}

fn config(d: &Path, red: &str, rpc: u16, web: u16) -> PathBuf {
    let archivos = d.join("archivos");
    std::fs::create_dir_all(&archivos).unwrap();
    // Aquí no se prueba la página: basta con que existan los archivos que entrega.
    for f in [
        "index.html",
        "estilo.css",
        "app.js",
        "worker.js",
        "nucleo.js",
        "nucleo_bg.wasm",
    ] {
        std::fs::write(archivos.join(f), f).unwrap();
    }
    let clave = d.join("clave-rpc");
    std::fs::write(&clave, CLAVE).unwrap();
    std::fs::set_permissions(&clave, std::fs::Permissions::from_mode(0o600)).unwrap();
    let p = d.join("web.toml");
    std::fs::write(
        &p,
        format!(
            "archivos = '{}'\n[servidor]\nred = '{red}'\nescuchar = '127.0.0.1:{web}'\n\
             peticiones_por_minuto = 500\nrpc = 'http://127.0.0.1:{rpc}'\n\
             rpc_usuario = 'cartera-web'\nrpc_contrasena_archivo = '{}'\n",
            archivos.display(),
            clave.display()
        ),
    )
    .unwrap();
    p
}

fn rpcauth() -> String {
    use hmac::{KeyInit, Mac};
    let mut m = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(b"sal").unwrap();
    m.update(CLAVE.as_bytes());
    format!("cartera-web:sal${}", hex::encode(m.finalize().into_bytes()))
}

/// La cartera web y `quantic-cli address` dan las mismas direcciones con la misma frase, en las
/// dos redes y también con contraseña BIP-39.
#[test]
fn mismas_direcciones_que_la_cli() {
    let d = carpeta("direcciones");
    let secreto = |n: &str, t: &str| {
        let p = d.0.join(n);
        std::fs::write(&p, t).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        p
    };
    let bip39 = secreto("bip39", "ñandú");
    for (i, red, frase, con_bip39) in [
        (0, "regtest", FRASE_1, false),
        (1, "testnet", FRASE_2, false),
        (2, "testnet", FRASE_1, true),
    ] {
        let f = secreto(&format!("frase{i}"), frase);
        let mut c = Command::new(binario("quantic-cli"));
        c.args(["--network", red, "address", "--listar", "5", "--sin-nodo"])
            .arg("--frase-archivo")
            .arg(&f);
        if con_bip39 {
            c.arg("--contrasena-archivo").arg(&bip39);
        }
        let o = c.output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{err}");
        let cli: Vec<String> = String::from_utf8(o.stdout)
            .unwrap()
            .lines()
            .map(|l| l.split_whitespace().nth(1).unwrap().to_string())
            .collect();
        let s = sesion(red, frase, if con_bip39 { "ñandú" } else { "" }).unwrap();
        assert_eq!(cli.len(), 5);
        assert_eq!(recepcion(&s, 5), cli, "{red}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enviar_de_punta_a_punta_y_rechazos() {
    let d = carpeta("e2e");
    let web = puerto();
    let arrancar = |exe: PathBuf, cfg: &Path| {
        let mut c = Command::new(exe);
        c.arg("--config").arg(cfg);
        c.stdout(Stdio::null()).stderr(Stdio::null());
        Proceso(c.spawn().unwrap())
    };
    // Los puertos del nodo se eligen antes de que los abra: si otro proceso tomó alguno en el
    // medio, el nodo termina diciendo que estaba en uso y se vuelve a arrancar con otros, solo
    // ante ese error (como `quantic_testkit::red`). Cualquier otra forma de no arrancar, o no
    // responder en 60 s, hace fallar la prueba con lo que escribió el nodo.
    let salida_nodo = d.0.join("nodo-salida.log");
    let cookie = d.0.join("datos/regtest/.cookie");
    let mut intentos = 0;
    let (nodo, rpc, _nodo_proc) = 'arranque: loop {
        intentos += 1;
        let (p2p, rpc) = (puerto(), puerto());
        let _ = std::fs::remove_dir_all(d.0.join("datos"));
        std::fs::write(
            d.0.join("nodo.toml"),
            format!(
                "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{p2p}'\n\
                 rpc_listen = '127.0.0.1:{rpc}'\ndnsseed = false\nfixedseeds = false\n\
                 rpcauth = ['{}']\nrpcwhitelist = ['cartera-web:{}']\n",
                d.0.join("datos").display(),
                rpcauth(),
                quantic_cartera_web::METODOS.join(",")
            ),
        )
        .unwrap();
        // La salida del nodo va a un archivo, para mostrarla si no llega a responder.
        let mut nodo_proc = {
            let mut c = Command::new(binario("quanticd"));
            c.arg("--config").arg(d.0.join("nodo.toml"));
            let f = std::fs::File::create(&salida_nodo).unwrap();
            c.stdout(f.try_clone().unwrap()).stderr(f);
            Proceso(c.spawn().unwrap())
        };
        let abrir = || {
            let c = std::fs::read_to_string(&cookie).ok()?;
            Some(Rpc::new(
                format!("http://127.0.0.1:{rpc}"),
                c.trim().to_string(),
            ))
        };
        let t = Instant::now();
        loop {
            if let Some(r) = abrir()
                && r.call("getblockchaininfo", vec![]).await.is_ok()
            {
                break 'arranque (r, rpc, nodo_proc);
            }
            let estado = nodo_proc.0.try_wait();
            let terminado = matches!(estado, Ok(Some(_)));
            let texto = std::fs::read_to_string(&salida_nodo).unwrap_or_default();
            if terminado && puerto_ocupado(&texto) && intentos < INTENTOS_PUERTO {
                break;
            }
            if terminado || t.elapsed() >= Duration::from_secs(60) {
                panic!(
                    "el nodo no responde (intento {intentos}; puertos p2p {p2p}, rpc {rpc}; \
                     proceso: {estado:?})\n--- salida del nodo ---\n{texto}"
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };

    // En mainnet, o con un nodo de otra red, el servidor no arranca.
    for (red, parte) in [
        ("mainnet", "no funciona en mainnet"),
        ("testnet", "el nodo es de Regtest"),
    ] {
        let o = Command::new(env!("CARGO_BIN_EXE_quantic-cartera-web"))
            .arg("--config")
            .arg(config(&d.0, red, rpc, web))
            .output()
            .unwrap();
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.code() == Some(1) && e.contains(parte), "{e}");
    }

    let exe = PathBuf::from(env!("CARGO_BIN_EXE_quantic-cartera-web"));
    let _web = arrancar(exe, &config(&d.0, "regtest", rpc, web));
    let w = Web {
        http: reqwest::Client::builder().no_proxy().build().unwrap(),
        url: format!("http://127.0.0.1:{web}"),
    };
    esperar("el servidor", || async {
        w.http.get(&w.url).send().await.is_ok()
    })
    .await;

    // Mainnet bloqueada también en el núcleo.
    let e = sesion("mainnet", FRASE_1, "").err().unwrap().to_string();
    assert!(e.contains("no funciona en mainnet"), "{e}");

    let mut a = sesion("regtest", FRASE_1, "").unwrap();
    let mut b = sesion("regtest", FRASE_2, "").unwrap();
    let (dir_a, dir_b) = (recepcion(&a, 2), recepcion(&b, 2));
    let minar = async |n: u32| {
        let p = vec![json!(n), json!(dir_a[0])];
        nodo.call("generatetoaddress", p).await.unwrap();
    };
    minar(101).await;
    let e = a.estado(&w).await.unwrap();
    assert_ne!(e.confirmado, "0.00000000");
    assert_eq!(e.direccion, dir_a[1], "la primera ya se usó");
    assert_eq!(e.movimientos.len(), 50);

    // Otra red, basura y montos malos: rechazados antes de firmar.
    let c = b.cartera().direcciones()[0].commitment;
    for (hrp, red) in [("qt", "mainnet"), ("tqt", "testnet")] {
        let otra = quantic_wallet::address::encode(hrp, &c).unwrap();
        let e = a.preparar(&w, &otra, "1").await.err().unwrap().to_string();
        assert!(e.contains(&format!("es de {red}")), "{e}");
    }
    for (destino, monto) in [
        ("nada", "1"),
        (dir_b[0].as_str(), "0"),
        (&dir_b[0], "-1"),
        (&dir_b[0], "1e3"),
        (&dir_b[0], "99999999"),
    ] {
        assert!(a.preparar(&w, destino, monto).await.is_err(), "{monto}");
    }

    let mempool = async || nodo.call("getrawmempool", vec![]).await.unwrap();
    let r = a.preparar(&w, &dir_b[0], "1.5").await.unwrap();
    assert_eq!((r.red, r.monto.as_str()), ("regtest", "1.50000000"));
    assert_eq!(r.destino, dir_b[0]);
    let q = |s: &str| quantic_cli::monto::parse_qtic(s).unwrap();
    assert_eq!(q(&r.total), q(&r.monto) + q(&r.tarifa));
    assert_eq!(mempool().await, json!([]), "preparar no envía");
    // Solo sale lo que el usuario vio, y una sola vez.
    assert!(a.enviar(&w, "otro").await.is_err());
    assert!(a.enviar(&w, &r.txid).await.is_err());
    let r = a.preparar(&w, &dir_b[0], "1.5").await.unwrap();
    // El nodo comprueba las dos firmas (Schnorr y ML-DSA-87) antes de aceptarla.
    assert_eq!(a.enviar(&w, &r.txid).await.unwrap(), r.txid);
    assert_eq!(mempool().await, json!([r.txid]));
    assert!(a.enviar(&w, &r.txid).await.is_err());
    minar(1).await;
    let e = b.estado(&w).await.unwrap();
    assert_eq!(e.confirmado, "1.50000000");
    assert_eq!(e.direccion, dir_b[1]);
    assert_eq!(e.movimientos[0].0, r.txid);

    // El servidor no reenvía nada más.
    for m in ["stop", "getrawmempool", "generatetoaddress"] {
        let (c, _) = w.crudo(&json!({ "method": m, "params": [] })).await;
        assert_eq!(c, 400, "{m}");
    }
    let r = w.http.get(&w.url).send().await.unwrap();
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; "));
    assert!(!csp.contains("unsafe-inline") && !csp.contains("http"));
    for ruta in ["../web.toml", "%2e%2e/web.toml", "web.toml"] {
        let r = w.http.get(format!("{}/{ruta}", w.url)).send().await;
        assert_eq!(r.unwrap().status().as_u16(), 404, "{ruta}");
    }
}

/// Nodo falso que contesta siempre que es de mainnet. No hay ninguna red detrás.
struct NodoDeMainnet;

impl Nodo for NodoDeMainnet {
    async fn call(&self, _: &str, _: Vec<Value>) -> anyhow::Result<Value> {
        Ok(json!({ "network": "Mainnet", "safe_mode": false }))
    }
}

/// El servidor y el núcleo solo aceptan testnet y regtest. En mainnet se niegan con un error
/// explícito, también si la configuración dice otra red pero el nodo es de mainnet.
#[tokio::test]
async fn se_niega_en_mainnet() {
    use std::io::{Read, Write};
    let d = carpeta("mainnet");
    let servidor = |red: &str, rpc: u16, web: u16| {
        let o = Command::new(env!("CARGO_BIN_EXE_quantic-cartera-web"))
            .arg("--config")
            .arg(config(&d.0, red, rpc, web))
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(1), "{red}");
        let e = String::from_utf8(o.stderr).unwrap();
        assert!(!e.contains("Cartera web de"), "no llega a atender: {e}");
        e
    };
    let e = servidor("mainnet", puerto(), puerto());
    assert!(e.contains("la cartera web no funciona en mainnet"), "{e}");

    let falso = TcpListener::bind(("127.0.0.1", puerto())).unwrap();
    let rpc = falso.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in falso.incoming() {
            let mut s = s.unwrap();
            let _ = s.read(&mut [0u8; 4096]);
            let b = r#"{"result":{"network":"Mainnet","safe_mode":false},"error":null}"#;
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{b}",
                b.len()
            );
        }
    });
    for red in ["testnet", "regtest"] {
        let e = servidor(red, rpc, puerto());
        assert!(e.contains("el nodo es de Mainnet"), "{red}: {e}");
    }

    for red in ["mainnet", "Mainnet", "main", ""] {
        assert!(sesion(red, FRASE_1, "").is_err(), "{red}");
    }
    let e = sesion("mainnet", FRASE_1, "").err().unwrap().to_string();
    assert!(e.contains("la cartera web no funciona en mainnet"), "{e}");
    for red in ["testnet", "regtest"] {
        let mut s = sesion(red, FRASE_1, "").unwrap();
        let e = s.estado(&NodoDeMainnet).await.err().unwrap().to_string();
        assert!(e.contains(&format!("no es de {red}")), "{e}");
        let a = recepcion(&s, 1).remove(0);
        let e = s.preparar(&NodoDeMainnet, &a, "1").await.err().unwrap();
        assert!(e.to_string().contains(&format!("no es de {red}")), "{e}");
    }
}
