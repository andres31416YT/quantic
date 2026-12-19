//! El faucet de verdad contra un `quanticd` regtest efímero: solo 127.0.0.1, carpeta temporal,
//! todo se apaga al terminar. Datos PRUEBA-NO-USAR.
//!
//! Necesita `quanticd` ya compilado (`cargo test --workspace` lo hace; si no,
//! `cargo build -p quantic-node`). Sin él falla: no se salta. Solo Unix: los secretos se leen de
//! archivos 0600.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use quantic_cli::{
    cartera::{self, Cartera},
    rpc::Rpc,
};
use quantic_consensus::ChainParams;
use serde_json::{Value, json};

/// Frases de PRUEBA (vectores públicos de BIP-39): nunca con fondos reales.
const FRASE_FAUCET: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                            zoo zoo zoo zoo zoo zoo vote";
const FRASE_USUARIO: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                             abandon abandon abandon abandon abandon abandon abandon abandon \
                             abandon abandon abandon abandon abandon abandon abandon art";
const CLAVE: &str = "PRUEBA-NO-USAR";
const QTIC: u64 = 100_000_000;

struct Proceso(Child);

impl Drop for Proceso {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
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

fn secreto(p: &Path, texto: &str) {
    std::fs::write(p, texto).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
}

/// Nodo regtest, con el usuario limitado del faucet, y una carpeta de trabajo.
struct Banco {
    _nodo: Proceso,
    dir: PathBuf,
    rpc_nodo: u16,
    nodo: Rpc,
}

impl Drop for Banco {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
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

impl Banco {
    async fn new(nombre: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("faucet-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (p2p, rpc_nodo) = (puerto(), puerto());
        let linea = rpcauth();
        std::fs::write(
            dir.join("nodo.toml"),
            format!(
                "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{p2p}'\n\
                 rpc_listen = '127.0.0.1:{rpc_nodo}'\ndnsseed = false\nfixedseeds = false\n\
                 rpcauth = ['{linea}']\nrpcwhitelist = ['faucet:{}']\n",
                dir.join("datos").display(),
                quantic_faucet::web::METODOS.join(",")
            ),
        )
        .unwrap();
        // target/<perfil>/deps/regtest-… → target/<perfil>/quanticd
        let exe = std::env::current_exe().unwrap();
        let quanticd = exe.parent().unwrap().parent().unwrap().join("quanticd");
        assert!(
            quanticd.exists(),
            "falta {}: cargo build -p quantic-node",
            quanticd.display()
        );
        let nodo = Command::new(quanticd)
            .arg("--config")
            .arg(dir.join("nodo.toml"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let _nodo = Proceso(nodo);
        let cookie = dir.join("datos/regtest/.cookie");
        let url = format!("http://127.0.0.1:{rpc_nodo}");
        let abrir =
            || std::fs::read_to_string(&cookie).map(|c| Rpc::new(url.clone(), c.trim().into()));
        esperar("el nodo", || async {
            match abrir() {
                Ok(r) => r.call("getblockchaininfo", vec![]).await.is_ok(),
                Err(_) => false,
            }
        })
        .await;
        secreto(&dir.join("clave-rpc"), CLAVE);
        secreto(&dir.join("frase"), FRASE_FAUCET);
        Self {
            _nodo,
            nodo: abrir().unwrap(),
            dir,
            rpc_nodo,
        }
    }

    async fn minar(&self, n: u64, a: &str) {
        self.nodo
            .call("generatetoaddress", vec![json!(n), json!(a)])
            .await
            .unwrap();
    }

    fn config(&self, red: &str, web: u16, peticiones: u32, extra: &str) -> PathBuf {
        let p = self.dir.join("faucet.toml");
        let d = self.dir.display();
        std::fs::write(
            &p,
            format!(
                "frase_archivo = '{d}/frase'\nestado = '{d}/estado'\nmonto = '0.5'\n{extra}\n\
                 [servidor]\npeticiones_por_minuto = {peticiones}\nred = '{red}'\n\
                 escuchar = '127.0.0.1:{web}'\nip_de_cabecera = true\n\
                 rpc = 'http://127.0.0.1:{}'\nrpc_usuario = 'faucet'\n\
                 rpc_contrasena_archivo = '{d}/clave-rpc'\n",
                self.rpc_nodo
            ),
        )
        .unwrap();
        p
    }

    /// Arranca el faucet; su salida se agrega a `faucet.log`.
    async fn faucet(&self, peticiones: u32, extra: &str) -> Faucet {
        let web = puerto();
        let cfg = self.config("regtest", web, peticiones, extra);
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("faucet.log"))
            .unwrap();
        let hijo = Command::new(env!("CARGO_BIN_EXE_quantic-faucet"))
            .arg("--config")
            .arg(cfg)
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .unwrap();
        let f = Faucet {
            _proceso: Proceso(hijo),
            url: format!("http://127.0.0.1:{web}"),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        };
        esperar("el faucet", || async {
            f.http.get(&f.url).send().await.is_ok()
        })
        .await;
        f
    }

    /// Ejecuta el faucet esperando que se niegue; devuelve su mensaje.
    fn se_niega(&self, red: &str) -> String {
        let cfg = self.config(red, puerto(), 9, "tope_diario = '1'\nreserva_minima = '1'");
        let o = Command::new(env!("CARGO_BIN_EXE_quantic-faucet"))
            .arg("--config")
            .arg(cfg)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(1));
        assert!(!self.dir.join("estado").exists(), "no llega a crear nada");
        String::from_utf8(o.stderr).unwrap()
    }
}

/// Línea `rpcauth` del usuario del faucet.
fn rpcauth() -> String {
    use hmac::{KeyInit, Mac};
    let mut m = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(b"sal").unwrap();
    m.update(CLAVE.as_bytes());
    format!("faucet:sal${}", hex::encode(m.finalize().into_bytes()))
}

struct Faucet {
    _proceso: Proceso,
    url: String,
    http: reqwest::Client,
}

impl Faucet {
    async fn enviar(&self, ip: &str, cuerpo: Value) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/enviar", self.url))
            // Lo primero lo inventa el visitante; cuenta lo último, que pone el proxy.
            .header("X-Forwarded-For", format!("203.0.113.99, {ip}"))
            .json(&cuerpo)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap())
    }

    async fn pedir(&self, ip: &str, a: &str) -> (u16, Value) {
        self.enviar(ip, json!({ "direccion": a })).await
    }
}

const SIN_CAPTCHA: &str = "captcha = false\nreserva_minima = '1'";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn envia_una_vez_y_los_topes_sobreviven_al_reinicio() {
    let b = Banco::new("topes").await;
    let p = ChainParams::regtest();
    let propia = Cartera::new(p.clone(), FRASE_FAUCET, "", 0).unwrap();
    let mut usuario = Cartera::new(p.clone(), FRASE_USUARIO, "", 0).unwrap();
    let a: Vec<String> = usuario.direcciones()[..4]
        .iter()
        .map(|d| usuario.texto(d).unwrap())
        .collect();
    // Varias monedas maduras: cada envío sin confirmar ocupa una.
    b.minar(105, &propia.texto(&propia.direcciones()[0]).unwrap())
        .await;

    let cfg = format!("{SIN_CAPTCHA}\ntope_diario = '1'");
    let f = b.faucet(50, &cfg).await;

    // Otra red o basura: rechazada, sin gastar el turno de esa IP.
    for hrp in ["qt", "tqt"] {
        let otra = quantic_wallet::address::encode(hrp, &usuario.direcciones()[0].commitment);
        let (c, r) = f.pedir("192.0.2.1", &otra.unwrap()).await;
        assert_eq!(c, 400, "{hrp}: {r}");
        assert!(r["error"].as_str().unwrap().contains("rqt1"), "{r}");
    }
    assert_eq!(f.pedir("192.0.2.1", "nada").await.0, 400);

    let (c, r) = f.pedir("192.0.2.1", &a[0]).await;
    assert_eq!(c, 200, "{r}");
    let mp = b.nodo.call("getrawmempool", vec![]).await.unwrap();
    assert_eq!(mp, json!([r["txid"]]));

    // Misma dirección desde otra IP, y misma IP con otra dirección.
    let (c, r) = f.pedir("192.0.2.2", &a[0]).await;
    assert_eq!(c, 429);
    assert!(r["error"].as_str().unwrap().contains("dirección"), "{r}");
    let (c, r) = f.pedir("192.0.2.1", &a[1]).await;
    assert_eq!(c, 429);
    assert!(r["error"].as_str().unwrap().contains("conexión"), "{r}");

    // Reinicio: los topes siguen.
    drop(f);
    let f = b.faucet(50, &cfg).await;
    assert_eq!(f.pedir("192.0.2.2", &a[0]).await.0, 429);
    assert_eq!(f.pedir("192.0.2.1", &a[1]).await.0, 429);
    // Segundo envío: llega al tope global de 1 QTIC; el tercero no sale, tampoco al reiniciar.
    let (c, r) = f.pedir("192.0.2.2", &a[1]).await;
    assert_eq!(c, 200, "{r}");
    drop(f);
    let f = b.faucet(50, &cfg).await;
    let (c, r) = f.pedir("192.0.2.3", &a[2]).await;
    assert_eq!(c, 429);
    assert!(r["error"].as_str().unwrap().contains("tope del día"), "{r}");

    b.minar(1, &propia.texto(&propia.direcciones()[0]).unwrap())
        .await;
    usuario.historial(&b.nodo).await.unwrap();
    let s = cartera::saldo(&usuario.monedas(&b.nodo).await.unwrap());
    assert_eq!(s.confirmado, QTIC);

    // Ni en disco ni en el registro: frase, contraseña, IP o dirección del visitante.
    drop(f);
    let topes = b.dir.join("estado/topes.json");
    let modo = std::fs::metadata(&topes).unwrap().permissions().mode();
    assert_eq!(modo & 0o777, 0o600);
    let log = std::fs::read_to_string(b.dir.join("faucet.log")).unwrap();
    assert!(log.contains("enviado: 0.50000000 QTIC"), "{log}");
    let todo = log + &std::fs::read_to_string(&topes).unwrap();
    for x in ["zoo", CLAVE, "192.0.2.", "203.0.113.", &a[0], &a[1]] {
        assert!(!todo.contains(x), "aparece {x}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reserva_minima_peticiones_y_captcha() {
    let b = Banco::new("reserva").await;
    let p = ChainParams::regtest();
    let propia = Cartera::new(p.clone(), FRASE_FAUCET, "", 0).unwrap();
    let a = Cartera::new(p, FRASE_USUARIO, "", 0).unwrap();
    let a = a.texto(&a.direcciones()[0]).unwrap();
    b.minar(102, &propia.texto(&propia.direcciones()[0]).unwrap())
        .await;

    // La reserva no deja enviar, y ese intento no gasta el turno.
    let f = b
        .faucet(
            50,
            "captcha = false\ntope_diario = '9'\nreserva_minima = '1000'",
        )
        .await;
    for _ in 0..2 {
        assert_eq!(f.pedir("192.0.2.1", &a).await.0, 503);
    }
    let mp = b.nodo.call("getrawmempool", vec![]).await.unwrap();
    assert_eq!(mp, json!([]));
    drop(f);

    let f = b
        .faucet(
            4,
            "captcha_bits = 8\ntope_diario = '9'\nreserva_minima = '1'",
        )
        .await;
    assert_eq!(f.pedir("192.0.2.1", &a).await.0, 403);
    let r: Value = f
        .http
        .get(format!("{}/reto", f.url))
        .header("X-Forwarded-For", "192.0.2.1")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (reto, bits) = (r["reto"].as_str().unwrap(), r["bits"].as_u64().unwrap());
    let nonce = (0u64..)
        .find(|n| {
            let t = format!("{reto}:{a}:{n}");
            let h = quantic_crypto::hash::sha256(t.as_bytes());
            u64::from(quantic_faucet::reto::bits_en_cero(&h)) >= bits
        })
        .unwrap();
    let cuerpo = json!({ "direccion": a, "reto": reto, "nonce": nonce });
    assert_eq!(
        f.enviar("192.0.2.7", cuerpo.clone()).await.0,
        403,
        "otra IP"
    );
    let (c, r) = f.enviar("192.0.2.1", cuerpo.clone()).await;
    assert_eq!(c, 200, "{r}");
    assert_eq!(
        f.enviar("192.0.2.1", cuerpo.clone()).await.0,
        403,
        "repetido"
    );
    // Quinta petición del minuto (si el minuto no cambió justo ahora).
    let mut codigos = Vec::new();
    for _ in 0..5 {
        codigos.push(f.enviar("192.0.2.1", cuerpo.clone()).await.0);
    }
    assert!(codigos.contains(&429), "{codigos:?}");

    // Sin la cabecera del proxy no se atiende: no se sabe quién pide.
    let r = f.http.get(format!("{}/reto", f.url)).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 400);
    // Un formulario de otra página no puede pedir en nombre del visitante.
    let r = f
        .http
        .post(format!("{}/enviar", f.url))
        .header("X-Forwarded-For", "192.0.2.8")
        .header("Content-Type", "text/plain")
        .body(cuerpo.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 415);
    let r = f.http.get(&f.url).send().await.unwrap();
    let csp = r.headers()["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("default-src 'none'; script-src 'self'"));
    assert!(!csp.contains("unsafe") && !csp.contains("http"));
    let html = r.text().await.unwrap();
    assert!(html.contains("Testnet sin valor."));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_arranca_en_mainnet_ni_con_un_nodo_de_otra_red() {
    let b = Banco::new("redes").await;
    let e = b.se_niega("mainnet");
    assert!(e.contains("no funciona en mainnet"), "{e}");
    // Configurado para testnet, pero el nodo es regtest.
    let e = b.se_niega("testnet");
    assert!(e.contains("el nodo es de Regtest"), "{e}");
    // La frase tiene que ser privada.
    let frase = b.dir.join("frase");
    std::fs::set_permissions(&frase, std::fs::Permissions::from_mode(0o644)).unwrap();
    let e = b.se_niega("regtest");
    assert!(e.contains("permisos 0644") && !e.contains("zoo"), "{e}");
}
