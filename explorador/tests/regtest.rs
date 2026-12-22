//! El explorador de verdad contra `quanticd` regtest efímeros: solo 127.0.0.1, carpetas
//! temporales, todo se apaga al terminar. Datos PRUEBA-NO-USAR.
//!
//! Necesita `quanticd` ya compilado (`cargo test --workspace` lo hace; si no,
//! `cargo build -p quantic-node`). Sin él falla: no se salta. Solo Unix: la contraseña RPC se lee
//! de un archivo 0600.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use quantic_cli::cartera::{self, Cartera};
use quantic_consensus::ChainParams;
use quantic_explorador::{CSP, METODOS, html};
use quantic_testkit::red::{INTENTOS_PUERTO, Nodo, Red, dice_puerto_ocupado, puerto_libre};
use reqwest::{StatusCode, redirect::Policy};
use serde_json::json;

/// Frase de PRUEBA (vector público de BIP-39): nunca con fondos reales.
const FRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                     zoo zoo zoo zoo vote";
/// Contraseña RPC del explorador en las pruebas: no puede aparecer en ninguna página ni registro.
const CLAVE: &str = "PRUEBA-NO-USAR-clave-del-explorador";
const QTIC: u64 = 100_000_000;

struct Proceso(Child);

impl Drop for Proceso {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Carpeta de una prueba; se borra al terminar.
struct Carpeta(PathBuf);

impl Carpeta {
    fn new(nombre: &str) -> Self {
        let d = std::env::temp_dir().join(format!("explorador-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let c = d.join("clave-rpc");
        std::fs::write(&c, CLAVE).unwrap();
        std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o600)).unwrap();
        Self(d)
    }
}

impl Drop for Carpeta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn quanticd() -> PathBuf {
    // target/<perfil>/deps/regtest-… → target/<perfil>/quanticd
    let exe = std::env::current_exe().unwrap();
    let q = exe.parent().unwrap().parent().unwrap().join("quanticd");
    assert!(
        q.exists(),
        "falta {}: cargo build -p quantic-node",
        q.display()
    );
    q
}

/// Línea de `rpcauth` del usuario `u` con la contraseña [`CLAVE`].
fn rpcauth(u: &str) -> String {
    use hmac::{KeyInit, Mac};
    let mut m = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(b"sal").unwrap();
    m.update(CLAVE.as_bytes());
    format!("{u}:sal${}", hex::encode(m.finalize().into_bytes()))
}

/// Configuración del nodo: el usuario `explorador` con exactamente [`METODOS`], y `txindex`.
fn extra_normal() -> String {
    extra_con("txindex = true\naddrindex = true")
}

/// El usuario `explorador` con exactamente [`METODOS`], y `indices`.
fn extra_con(indices: &str) -> String {
    format!(
        "rpcauth = ['{}']\nrpcwhitelist = ['explorador:{}']\n{indices}\n",
        rpcauth("explorador"),
        METODOS.join(",")
    )
}

/// Un nodo regtest suelto: se conecta solo a un puerto donde no escucha nadie.
async fn nodo(dir: &Path, extra: &str) -> Nodo {
    Nodo::arrancar_libre(&quanticd(), dir, puerto_libre(), extra).await
}

struct Explorador {
    proceso: Proceso,
    url: String,
    http: reqwest::Client,
    log: PathBuf,
}

/// Arranca el explorador contra el nodo del puerto RPC `rpc`, con el usuario `usuario`. `Err`
/// con lo que escribió si terminó solo (salvo por un puerto ocupado: entonces prueba con otro).
async fn intentar_explorador(
    dir: &Path,
    rpc: u16,
    usuario: &str,
    red: &str,
    peticiones: u32,
) -> Result<Explorador, String> {
    for _ in 0..INTENTOS_PUERTO {
        let web = puerto_libre();
        let cfg = dir.join(format!("explorador-{usuario}.toml"));
        std::fs::write(
            &cfg,
            format!(
                "[servidor]\nred = '{red}'\nescuchar = '127.0.0.1:{web}'\nip_de_cabecera = true\n\
                 peticiones_por_minuto = {peticiones}\nrpc = 'http://127.0.0.1:{rpc}'\n\
                 rpc_usuario = '{usuario}'\nrpc_contrasena_archivo = '{}'\n",
                dir.join("clave-rpc").display()
            ),
        )
        .unwrap();
        let log = dir.join(format!("explorador-{usuario}.log"));
        let salida = std::fs::File::create(&log).unwrap();
        let hijo = Command::new(env!("CARGO_BIN_EXE_quantic-explorador"))
            .arg("--config")
            .arg(&cfg)
            .stdout(salida.try_clone().unwrap())
            .stderr(salida)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let mut e = Explorador {
            proceso: Proceso(hijo),
            url: format!("http://127.0.0.1:{web}"),
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .build()
                .unwrap(),
            log,
        };
        let inicio = Instant::now();
        loop {
            if e.http
                .get(format!("{}/estilo.css", e.url))
                .header("X-Forwarded-For", "192.0.2.250")
                .send()
                .await
                .is_ok()
            {
                return Ok(e);
            }
            if let Some(s) = e.proceso.0.try_wait().unwrap() {
                let texto = std::fs::read_to_string(&e.log).unwrap_or_default();
                if dice_puerto_ocupado(&texto) {
                    break;
                }
                return Err(format!("{s}\n{texto}"));
            }
            assert!(
                inicio.elapsed() < Duration::from_secs(60),
                "el explorador no arrancó"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    panic!("puerto ocupado en los {INTENTOS_PUERTO} intentos");
}

async fn explorador(dir: &Path, n: &Nodo) -> Explorador {
    intentar_explorador(dir, n.rpc_port, "explorador", "regtest", 1000)
        .await
        .unwrap_or_else(|log| panic!("el explorador no arrancó: {log}"))
}

impl Explorador {
    /// GET desde la IP `ip` (cabecera del proxy): código, `Location` y cuerpo.
    async fn get_desde(&self, ip: &str, ruta: &str) -> (StatusCode, String, String) {
        let r = self
            .http
            .get(format!("{}{ruta}", self.url))
            .header("X-Forwarded-For", ip)
            .send()
            .await
            .unwrap();
        let h = r.headers();
        assert_eq!(h["content-security-policy"], CSP, "{ruta}");
        assert_eq!(h["x-frame-options"], "DENY", "{ruta}");
        assert_eq!(h["x-content-type-options"], "nosniff", "{ruta}");
        assert!(h.get("set-cookie").is_none(), "{ruta}");
        let ir = h
            .get("location")
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let codigo = r.status();
        let cuerpo = r.text().await.unwrap();
        assert!(!cuerpo.contains(CLAVE), "{ruta}");
        (codigo, ir, cuerpo)
    }

    async fn get(&self, ruta: &str) -> (StatusCode, String, String) {
        self.get_desde("192.0.2.1", ruta).await
    }

    fn sigue_vivo(&mut self) -> bool {
        self.proceso.0.try_wait().unwrap().is_none()
    }

    fn registro(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paginas_normales_y_buscador() {
    let d = Carpeta::new("normal");
    let n = nodo(&d.0.join("nodo"), &extra_normal()).await;
    let p = ChainParams::regtest();
    let mut c = Cartera::new(p, FRASE, "", 0).unwrap();
    let a0 = c.texto(&c.direcciones()[0]).unwrap();
    let a1 = c.texto(&c.direcciones()[1]).unwrap();
    // Monedas maduras para gastar.
    n.minar(101, &a0).await;
    let envio = c.preparar_envio(&n.rpc, &a1, QTIC, None).await.unwrap();
    let txid = cartera::enviar(&n.rpc, &envio).await.unwrap();
    let e = explorador(&d.0, &n).await;

    // Inicio.
    let (s, _, b) = e.get("/").await;
    assert_eq!(s, 200, "{b}");
    for parte in [
        "<span class=\"red\">regtest</span>",
        "Sus monedas no tienen valor",
        "Últimos bloques",
        "href=\"/altura/101\"",
        "href=\"/altura/92\"",
        "Dificultad",
        "Transacciones pendientes</th><td>1 (",
        "Índice de transacciones</th><td>sí",
    ] {
        assert!(b.contains(parte), "{parte}\n{b}");
    }
    assert!(!b.contains("href=\"/altura/91\""), "solo los últimos 10");
    assert!(!b.contains("<script"));

    // La tx en la mempool: comisión, tamaño y firmas por esquema.
    let ruta_tx = format!("/tx/{txid}");
    let (s, _, b) = e.get(&ruta_tx).await;
    assert_eq!(s, 200, "{b}");
    let firmas = |b: &str, esquema: &str, bytes: &str| {
        assert!(
            b.contains(&format!(
                "<th scope=\"row\">Firmas {esquema}</th><td>{bytes} bytes"
            )),
            "{esquema} {bytes}\n{b}"
        );
    };
    assert!(b.contains("En la mempool"), "{b}");
    assert!(
        b.contains(&html::e(&html::qtic(envio.tarifa))),
        "comisión\n{b}"
    );
    let ne = envio.tx.inputs.len();
    firmas(&b, "Schnorr", &html::miles(64 * ne as u64));
    firmas(&b, "ML-DSA-87", &html::miles(4627 * ne as u64));
    firmas(&b, "SLH-DSA (recuperación)", "0");
    assert!(b.contains(&html::e(&a1)), "dirección de destino\n{b}");

    // Confirmada: la misma página dice en qué bloque.
    n.minar(1, &a0).await;
    let punta = n.punta().await;
    let (s, _, b) = e.get(&ruta_tx).await;
    assert_eq!(s, 200, "{b}");
    assert!(
        b.contains(&format!(
            "1 en el bloque <a class=\"h\" href=\"/bloque/{punta}\""
        )),
        "{b}"
    );
    assert!(b.contains(&html::e(&html::qtic(envio.tarifa))), "{b}");

    // El bloque: encabezado, tamaño, peso, comisiones, minería fusionada y transacciones.
    let (s, _, b) = e.get(&format!("/bloque/{punta}")).await;
    assert_eq!(s, 200, "{b}");
    for parte in [
        "<title>Bloque 102 ",
        "Confirmaciones</th><td>1</td>",
        "Bloque anterior",
        "Raíz de Merkle",
        "Peso</th><td>",
        "Propinas cobradas",
        "Subsidio de la altura",
        "no disponible: el nodo no da la tarifa base",
        "no usa minería fusionada",
        "Página 1 de 1.",
        &format!("href=\"/tx/{txid}?bloque={punta}\""),
    ] {
        assert!(b.contains(parte), "{parte}\n{b}");
    }
    assert!(!b.contains("Bloque siguiente"));
    let (s, _, _) = e.get(&format!("/bloque/{punta}?pagina=1")).await;
    assert_eq!(s, 200);
    let (s, _, _) = e.get(&format!("/bloque/{punta}?pagina=2")).await;
    assert_eq!(s, 404);
    for malo in ["0", "abc", "-1", "1e2", "99999999999999999999999"] {
        let (s, _, b) = e.get(&format!("/bloque/{punta}?pagina={malo}")).await;
        assert!(s == 400 || s == 404, "{malo}: {s}\n{b}");
    }
    // El anterior tiene enlace al siguiente.
    let anterior = n.rpc("getblockhash", vec![json!(101)]).await;
    let (_, _, b) = e
        .get(&format!("/bloque/{}", anterior.as_str().unwrap()))
        .await;
    assert!(b.contains(&format!(
        "Bloque siguiente</th><td><a class=\"h\" href=\"/bloque/{punta}\""
    )));

    // Una tx desde la página de su bloque (con el bloque en la ruta).
    let (s, _, _) = e.get(&format!("/tx/{txid}?bloque={punta}")).await;
    assert_eq!(s, 200);
    // La coinbase no paga comisión.
    let bloque = n.rpc("getblock", vec![json!(punta), json!(1)]).await;
    let coinbase = bloque["tx"][0].as_str().unwrap();
    let (s, _, b) = e.get(&format!("/tx/{coinbase}")).await;
    assert_eq!(s, 200, "{b}");
    assert!(
        b.contains("es la coinbase") && b.contains("Coinbase: monedas nuevas"),
        "{b}"
    );

    // Buscador: altura, hash de bloque (también en mayúsculas) y txid.
    let genesis = n.rpc("getblockhash", vec![json!(0)]).await;
    let genesis = genesis.as_str().unwrap();
    for (q, destino) in [
        ("102".to_string(), format!("/bloque/{punta}")),
        (" 0 ".to_string(), format!("/bloque/{genesis}")),
        (punta.clone(), format!("/bloque/{punta}")),
        (punta.to_uppercase(), format!("/bloque/{punta}")),
        (txid.clone(), format!("/tx/{txid}")),
    ] {
        let (s, ir, b) = e.get(&format!("/buscar?q={}", q.replace(' ', "+"))).await;
        assert_eq!(
            (s, ir.as_str()),
            (StatusCode::SEE_OTHER, destino.as_str()),
            "{q}\n{b}"
        );
    }
    let (s, ir, _) = e.get("/altura/0").await;
    assert_eq!((s.as_u16(), ir), (303, format!("/bloque/{genesis}")));
    let (s, ir, _) = e.get("/buscar?q=").await;
    assert_eq!((s.as_u16(), ir.as_str()), (303, "/"));

    // Ni la contraseña ni las búsquedas van al registro.
    let r = e.registro();
    assert!(!r.contains(CLAVE) && !r.contains(&txid), "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn entradas_invalidas_y_texto_malicioso() {
    let d = Carpeta::new("invalidas");
    let n = nodo(&d.0.join("nodo"), &extra_normal()).await;
    n.minar(
        3,
        &Cartera::new(ChainParams::regtest(), FRASE, "", 0)
            .map(|c| c.texto(&c.direcciones()[0]).unwrap())
            .unwrap(),
    )
    .await;
    let e = explorador(&d.0, &n).await;
    let nada = "00".repeat(48);
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let compromiso = c.direcciones()[0].commitment;
    let mainnet = quantic_wallet::address::encode("qt", &compromiso).unwrap();
    let testnet = quantic_wallet::address::encode("tqt", &compromiso).unwrap();
    for (ruta, codigo, parte) in [
        (
            format!("/bloque/{nada}"),
            404,
            "No hay ningún bloque con ese hash",
        ),
        (
            format!("/tx/{nada}"),
            404,
            "No hay ninguna transacción con ese txid",
        ),
        (
            format!("/tx/{nada}?bloque={nada}"),
            404,
            "no está en ese bloque",
        ),
        ("/altura/4".into(), 404, "no llega tan lejos"),
        (
            "/altura/18446744073709551615".into(),
            404,
            "no llega tan lejos",
        ),
        ("/altura/18446744073709551616".into(), 400, "número entero"),
        ("/altura/-1".into(), 400, "número entero"),
        ("/altura/1.5".into(), 400, "número entero"),
        ("/bloque/zz".into(), 400, "96 caracteres"),
        (format!("/bloque/{}", "a".repeat(97)), 400, "96 caracteres"),
        (format!("/tx/{}", "g".repeat(96)), 400, "96 caracteres"),
        (
            format!("/tx/{nada}?bloque=xyz"),
            400,
            "no es un hash válido",
        ),
        ("/buscar?q=hola".into(), 400, "no es una altura"),
        (
            format!("/buscar?q={}", "a".repeat(201)),
            400,
            "demasiado larga",
        ),
        ("/no-existe".into(), 404, "Esa página no existe"),
        ("/bloque/".into(), 404, "Esa página no existe"),
        (
            "/direccion/hola".into(),
            400,
            "No es una dirección válida de esta red",
        ),
        (
            format!("/direccion/{}", "q".repeat(121)),
            400,
            "No es una dirección válida",
        ),
        (format!("/direccion/{mainnet}"), 400, "es de mainnet"),
        (format!("/buscar?q={testnet}"), 400, "es de testnet"),
        ("/l2?hasta=-1".into(), 400, "número entero"),
        ("/l2?hasta=abc".into(), 400, "número entero"),
    ] {
        let (s, _, b) = e.get(&ruta).await;
        assert_eq!(s.as_u16(), codigo, "{ruta}\n{b}");
        assert!(b.contains(parte), "{ruta}: {parte}\n{b}");
        assert!(b.contains("Sus monedas no tienen valor"), "{ruta}");
    }
    // Lo que escribe el visitante vuelve escapado, nunca como HTML.
    for (q, escapado) in [
        (
            "%3Cscript%3Ealert(1)%3C%2Fscript%3E",
            "«&lt;script&gt;alert(1)&lt;/script&gt;»",
        ),
        (
            "%22%3E%3Cimg%20src%3Dx%20onerror%3Dalert(1)%3E",
            "«&quot;&gt;&lt;img src=x onerror=alert(1)&gt;»",
        ),
        ("%27%3B--%20%26amp%3B", "«&#39;;-- &amp;amp;»"),
    ] {
        let (s, _, b) = e.get(&format!("/buscar?q={q}")).await;
        assert_eq!(s, 400, "{q}");
        assert!(b.contains(escapado), "{q}\n{b}");
        assert!(
            !b.contains("<script>alert") && !b.contains("<img"),
            "{q}\n{b}"
        );
    }
    let (s, _, b) = e.get("/bloque/%3Cscript%3E").await;
    assert_eq!(s, 400);
    assert!(!b.contains("<script>"));
    // Solo GET.
    let r = e
        .http
        .post(format!("{}/", e.url))
        .header("X-Forwarded-For", "192.0.2.1")
        .body("x")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 405);
    assert_eq!(r.headers()["content-security-policy"], CSP);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn limite_de_peticiones_por_ip() {
    let d = Carpeta::new("limite");
    let n = nodo(&d.0.join("nodo"), &extra_normal()).await;
    let e = intentar_explorador(&d.0, n.rpc_port, "explorador", "regtest", 5)
        .await
        .unwrap();
    // Si el minuto cambia en medio, la cuenta empieza de cero: se repite con otra IP.
    for intento in 0..3 {
        let minuto = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                / 60
        };
        let antes = minuto();
        let ip = format!("198.51.100.{intento}");
        let mut codigos = Vec::new();
        for _ in 0..6 {
            codigos.push(e.get_desde(&ip, "/").await.0.as_u16());
        }
        let otra = e.get_desde(&format!("203.0.113.{intento}"), "/").await;
        if minuto() != antes {
            continue;
        }
        assert_eq!(codigos, [200, 200, 200, 200, 200, 429]);
        assert_eq!(otra.0, 200);
        assert!(
            e.get_desde(&ip, "/")
                .await
                .2
                .contains("Demasiadas peticiones")
        );
        return;
    }
    panic!("el minuto cambió en los 3 intentos");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn con_el_nodo_apagado_avisa_y_sigue_vivo() {
    let d = Carpeta::new("apagado");
    let n = nodo(&d.0.join("nodo"), &extra_normal()).await;
    let mut e = explorador(&d.0, &n).await;
    assert_eq!(e.get("/").await.0, 200);
    drop(n);
    for ruta in ["/", &format!("/bloque/{}", "00".repeat(48)), "/buscar?q=1"] {
        let (s, _, b) = e.get(ruta).await;
        assert_eq!(s, 502, "{ruta}\n{b}");
        assert!(b.contains("El nodo no responde"), "{b}");
    }
    assert!(e.sigue_vivo());
    assert!(!e.registro().contains(CLAVE));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reorganizacion() {
    let d = Carpeta::new("reorg");
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let (a0, a1) = (
        c.texto(&c.direcciones()[0]).unwrap(),
        c.texto(&c.direcciones()[1]).unwrap(),
    );
    // Cuatro nodos en anillo (el arnés de pruebas-red); el explorador mira el nodo 0.
    let red = Red::arrancar(
        quanticd().to_str().unwrap(),
        "explorador-reorg",
        &extra_normal(),
    )
    .await;
    let e = explorador(&d.0, &red.nodos[0]).await;
    red.partir().await;
    let perdido = red.minar(0, 2, &a0, &[0, 1]).await;
    let ganador = red.minar(2, 4, &a1, &[2, 3]).await;
    let (s, _, html) = e.get(&format!("/bloque/{perdido}")).await;
    assert_eq!(s, 200);
    assert!(html.contains("Confirmaciones</th><td>1</td>"), "{html}");

    // Al unirse, el nodo 0 pasa a la cadena más larga.
    red.unir().await;
    red.esperar_punta(&[0, 1, 2, 3], &ganador).await;
    let (s, _, html) = e.get(&format!("/bloque/{perdido}")).await;
    assert_eq!(s, 200);
    assert!(html.contains("no está en la cadena activa"), "{html}");
    assert!(!html.contains("Bloque siguiente"));
    let (s, ir, _) = e.get("/altura/2").await;
    let nuevo = red.nodos[2].rpc("getblockhash", vec![json!(2)]).await;
    assert_eq!(
        (s.as_u16(), ir),
        (303, format!("/bloque/{}", nuevo.as_str().unwrap()))
    );
    assert_ne!(nuevo.as_str().unwrap(), perdido);
    let (_, _, html) = e.get("/").await;
    assert!(html.contains("href=\"/altura/4\""), "{html}");
    assert!(!html.contains("href=\"/altura/5\""), "{html}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sin_la_lista_exacta_de_metodos_no_arranca() {
    let d = Carpeta::new("permisos");
    let sin_getblock: Vec<_> = METODOS
        .iter()
        .filter(|m| **m != "getblock")
        .copied()
        .collect();
    let extra = format!(
        "rpcauth = ['{}', '{}', '{}', '{}']\nrpcwhitelist = ['explorador:{}', \
         'falta:{}', 'sobra:{},getconnectioncount']\n",
        rpcauth("explorador"),
        rpcauth("todo"),
        rpcauth("falta"),
        rpcauth("sobra"),
        METODOS.join(","),
        sin_getblock.join(","),
        METODOS.join(","),
    );
    let n = nodo(&d.0.join("nodo"), &extra).await;
    for (usuario, red, parte) in [
        ("todo", "regtest", "puede llamar a métodos que no necesita"),
        ("sobra", "regtest", "puede llamar a métodos que no necesita"),
        ("falta", "regtest", "no puede llamar a getblock"),
        ("explorador", "testnet", "el nodo es de Regtest"),
    ] {
        let log = intentar_explorador(&d.0, n.rpc_port, usuario, red, 10)
            .await
            .err()
            .unwrap_or_else(|| panic!("{usuario} en {red} arrancó"));
        assert!(log.contains(parte), "{usuario}: {log}");
        assert!(!log.contains("exit status: 0"), "{log}");
        assert!(!log.contains(CLAVE), "{log}");
    }
    // El correcto arranca.
    let e = explorador(&d.0, &n).await;
    assert_eq!(e.get("/").await.0, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direcciones_y_compromisos_l2() {
    let d = Carpeta::new("direcciones");
    let n = nodo(&d.0.join("nodo"), &extra_normal()).await;
    let mut c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let a0 = c.texto(&c.direcciones()[0]).unwrap();
    let a1 = c.texto(&c.direcciones()[1]).unwrap();
    n.minar(101, &a0).await;
    // Un pago normal y una raíz de L2 publicada (clase 0x0002).
    let envio = c.preparar_envio(&n.rpc, &a1, QTIC, None).await.unwrap();
    let pago = cartera::enviar(&n.rpc, &envio).await.unwrap();
    let e = explorador(&d.0, &n).await;
    let raiz = [0xabu8; 32];
    let l2 = c
        .preparar_envio_con_compromiso_l2(&n.rpc, &[(a1.clone(), QTIC)], raiz, None)
        .await
        .unwrap();
    let publicada = cartera::enviar(&n.rpc, &l2).await.unwrap();

    // En la mempool todavía no cuenta.
    let (s, _, b) = e.get(&format!("/direccion/{a1}")).await;
    assert_eq!(s, 200, "{b}");
    assert!(
        b.contains("Saldo confirmado</th><td>0.00000000 QTIC"),
        "{b}"
    );
    let (_, _, b) = e.get("/l2").await;
    assert!(b.contains("Ningún compromiso L2"), "{b}");

    n.minar(1, &a0).await;
    let punta = n.punta().await;
    let (s, _, b) = e.get(&format!("/direccion/{a1}")).await;
    assert_eq!(s, 200, "{b}");
    for parte in [
        "Saldo confirmado</th><td>2.00000000 QTIC",
        "Total recibido</th><td>2.00000000 QTIC",
        "Transacciones</th><td>2</td>",
        &format!("href=\"/tx/{pago}\""),
        &format!("href=\"/tx/{publicada}\""),
    ] {
        assert!(b.contains(parte), "{parte}\n{b}");
    }
    // La dirección del destino enlaza a su página, y el buscador la encuentra.
    let (_, _, b) = e.get(&format!("/tx/{pago}")).await;
    assert!(b.contains(&format!("href=\"/direccion/{a1}\"")), "{b}");
    let (s, ir, _) = e.get(&format!("/buscar?q={a1}")).await;
    assert_eq!((s.as_u16(), ir), (303, format!("/direccion/{a1}")));

    // Historial paginado de la que minó: 102 coinbase y dos gastos → 5 páginas de 25.
    let (s, _, b) = e.get(&format!("/direccion/{a0}")).await;
    assert_eq!(s, 200, "{b}");
    assert!(b.contains("Página 1 de 5"), "{b}");
    assert!(
        b.contains(&format!("href=\"/direccion/{a0}?pagina=2\">Siguiente")),
        "{b}"
    );
    assert!(b.contains("coinbase sin madurar"), "{b}");
    let (s, _, b) = e.get(&format!("/direccion/{a0}?pagina=5")).await;
    assert_eq!(s, 200, "{b}");
    assert!(!b.contains("Siguiente"), "{b}");
    assert_eq!(e.get(&format!("/direccion/{a0}?pagina=6")).await.0, 404);
    assert_eq!(e.get(&format!("/direccion/{a0}?pagina=x")).await.0, 400);

    // La raíz publicada, con su bloque, y el aviso de que solo se ve la raíz.
    let (s, _, b) = e.get("/l2").await;
    assert_eq!(s, 200, "{b}");
    for parte in [
        hex::encode(raiz),
        format!("href=\"/bloque/{punta}\""),
        format!("href=\"/tx/{publicada}?bloque={punta}\""),
        "El explorador solo ve esa raíz".into(),
        "no ve las transacciones de la L2".into(),
    ] {
        assert!(b.contains(&parte), "{parte}\n{b}");
    }
    assert!(b.contains("Bloques 83 a 102"), "{b}");
    assert!(b.contains("href=\"/l2?hasta=82\">Anteriores"), "{b}");
    // Más abajo no hay nada, y una altura de más se corta en la punta.
    let (_, _, b) = e.get("/l2?hasta=82").await;
    assert!(
        b.contains("Ningún compromiso L2") && b.contains("Bloques 63 a 82"),
        "{b}"
    );
    let (_, _, b) = e.get("/l2?hasta=99999999").await;
    assert!(b.contains("Bloques 83 a 102"), "{b}");
    let (_, _, b) = e.get("/l2?hasta=10").await;
    assert!(
        b.contains("Bloques 0 a 10") && !b.contains("Anteriores"),
        "{b}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sin_addrindex_avisa() {
    let d = Carpeta::new("sin-addrindex");
    let n = nodo(&d.0.join("nodo"), &extra_con("txindex = true")).await;
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let a0 = c.texto(&c.direcciones()[0]).unwrap();
    n.minar(2, &a0).await;
    let e = explorador(&d.0, &n).await;
    let (s, _, b) = e.get(&format!("/direccion/{a0}")).await;
    assert_eq!(s, 200, "{b}");
    assert!(
        b.contains("Este nodo no tiene índice de direcciones (addrindex)"),
        "{b}"
    );
    assert!(!b.contains("Saldo confirmado"), "{b}");
}
