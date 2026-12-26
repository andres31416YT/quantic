//! Miembros separados (`quantic-l2-miembro`) contra un `quanticd` regtest efímero: cada miembro
//! es un proceso con una sola llave de PRUEBA y su propio usuario RPC; el servicio solo junta
//! firmas. Solo 127.0.0.1, carpetas temporales, todo se apaga al terminar.
//!
//! - Con 11 de 15 se publica, aunque haya miembros caídos, uno lento y otros que mandan firmas
//!   malas o respuestas sin autenticar.
//! - Con 10 no se publica nada; al volver el que faltaba, se publica el mismo lote.
//! - Un coordinador malicioso (aquí, la prueba con la clave de un miembro) no consigue firma para
//!   un lote inválido, para una transacción que no sale del lote, ni para dos lotes con el mismo
//!   número, tampoco después de reiniciar al miembro. Y el miembro no avanza con un lote que su
//!   nodo no conoce.
//!
//! Necesita `quanticd` ya compilado. Solo Unix: los secretos se leen de archivos 0600.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use quantic_cli::cartera::{self, Cartera};
use quantic_consensus::ChainParams;
use quantic_crypto::{hybrid, ids};
use quantic_l2_federada::puente::Hechos;
use quantic_l2_federada::{
    codigo,
    puente::{Parametros, Puente},
    tx::{Firmada, Tx, id_de},
};
use quantic_l2_servicio::{
    METODOS, PorRpc, TASA_TOPE_POR_DEFECTO, autenticacion as aut, llave_de_prueba,
    miembro::{Firma, LIMITE_TARIFAS_POR_DEFECTO, PideFirma},
    tasa_maxima,
};
use quantic_primitives::{Encodable, Hash48, OutPoint};
use quantic_testkit::{
    carga::{Cuenta, Firmante, Lista, plan_fijo},
    red::{INTENTOS_PUERTO, Nodo, Red, dice_puerto_ocupado, puerto_libre},
};
use quantic_wallet::address;
use reqwest::StatusCode;
use serde_json::{Value, json};

const FRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                     zoo zoo zoo zoo vote";
const CLAVE: &str = "PRUEBA-NO-USAR-clave-de-los-miembros-l2";
const QTIC: u64 = 100_000_000;
const T_R: u32 = 40;
const T_D: u32 = 60;

fn llave(n: u8) -> hybrid::SecretKey {
    llave_de_prueba(&[n; 32]).unwrap()
}

fn id(n: u8) -> Hash48 {
    id_de(&llave(n).public())
}

/// La llave del miembro con índice `i` es `llave(i + 1)`.
fn params() -> Parametros {
    Parametros {
        federacion: (1..=15).map(|n| llave(n).public()).collect(),
        k: 11,
        consejo: (101..=107).map(|n| llave(n).public()).collect(),
        k_consejo: 5,
        t_r: T_R,
        t_d: T_D,
        c_dep: 30,
        cuenta_tarifas: id(250),
    }
}

/// Clave HMAC de PRUEBA que comparte el miembro `i` con el coordinador.
fn clave(i: usize) -> Vec<u8> {
    let mut c = b"PRUEBA-NO-USAR-hmac-".to_vec();
    c.extend_from_slice(&[u8::try_from(i).unwrap(); 12]);
    c
}

struct Proceso(Child);

impl Drop for Proceso {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Carpeta(PathBuf);

impl Carpeta {
    fn new(nombre: &str) -> Self {
        let d = std::env::temp_dir().join(format!("miembros-l2-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        privado(&d.join("clave-rpc"), CLAVE);
        for i in 0..15 {
            privado(
                &d.join(format!("llave-{i}")),
                &format!("{}\n", hex::encode([u8::try_from(i + 1).unwrap(); 32])),
            );
            privado(&d.join(format!("hmac-{i}")), &hex::encode(clave(i)));
        }
        let publicas = |r: std::ops::RangeInclusive<u8>| -> String {
            r.map(|n| {
                let pk = llave(n).public();
                format!("{}{}\n", hex::encode(pk.schnorr), hex::encode(&pk.mldsa))
            })
            .collect()
        };
        std::fs::write(d.join("federacion"), publicas(1..=15)).unwrap();
        std::fs::write(d.join("consejo"), publicas(101..=107)).unwrap();
        Self(d)
    }
}

impl Drop for Carpeta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn privado(p: &Path, t: &str) {
    std::fs::write(p, t).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn quanticd() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let q = exe.parent().unwrap().parent().unwrap().join("quanticd");
    assert!(
        q.exists(),
        "falta {}: cargo build -p quantic-node",
        q.display()
    );
    q
}

fn rpcauth(u: &str) -> String {
    use hmac::{KeyInit, Mac};
    let mut m = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(b"sal").unwrap();
    m.update(CLAVE.as_bytes());
    format!("{u}:sal${}", hex::encode(m.finalize().into_bytes()))
}

fn comun(d: &Path) -> String {
    format!(
        "federacion_llaves = '{d}/federacion'\nconsejo_llaves = '{d}/consejo'\n\
         k = 11\nk_consejo = 5\nt_r = {T_R}\nt_d = {T_D}\ncuenta_tarifas = '{}'\n",
        hex::encode(id(250).0),
        d = d.display()
    )
}

fn inicial_txt(o: &OutPoint) -> String {
    format!("{}:{}", hex::encode(o.txid.0), o.vout)
}

/// Un proceso que atiende HTTP en loopback.
struct Atiende {
    p: Proceso,
    url: String,
    log: PathBuf,
}

/// Arranca `bin` con la configuración que da `cfg(puerto)` y las variables de `entorno`, y
/// espera a que responda `/estado`.
async fn lanzar_con(
    bin: &str,
    dir: &Path,
    nombre: &str,
    entorno: &[(&str, &str)],
    cfg: impl Fn(u16) -> String,
) -> Atiende {
    let http = cliente();
    for _ in 0..INTENTOS_PUERTO {
        let puerto = puerto_libre();
        let ruta = dir.join(format!("{nombre}.toml"));
        std::fs::write(&ruta, cfg(puerto)).unwrap();
        let log = dir.join(format!("{nombre}.log"));
        let salida = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let hijo = Command::new(bin)
            .arg("--config")
            .arg(&ruta)
            .stdout(salida.try_clone().unwrap())
            .stderr(salida)
            .stdin(Stdio::null())
            .envs(entorno.iter().copied())
            .spawn()
            .unwrap();
        let mut a = Atiende {
            p: Proceso(hijo),
            url: format!("http://127.0.0.1:{puerto}"),
            log,
        };
        let fin = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(Some(_)) = a.p.0.try_wait() {
                let t = std::fs::read_to_string(&a.log).unwrap_or_default();
                if dice_puerto_ocupado(&t) {
                    break;
                }
                panic!("{nombre} terminó: {t}");
            }
            if http.get(format!("{}/estado", a.url)).send().await.is_ok() {
                return a;
            }
            assert!(Instant::now() < fin, "{nombre} no respondió");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    panic!("sin puerto libre para {nombre}");
}

fn cliente() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(120))
        .build()
        .unwrap()
}

async fn miembro(dir: &Path, i: usize, rpc: u16, inicial: &OutPoint) -> Atiende {
    miembro_con(dir, i, rpc, inicial, &[]).await
}

async fn miembro_con(
    dir: &Path,
    i: usize,
    rpc: u16,
    inicial: &OutPoint,
    entorno: &[(&str, &str)],
) -> Atiende {
    miembro_extra(dir, i, rpc, inicial, entorno, "").await
}

/// Como [`miembro_con`], con `extra` al final de la sección `[miembro]`.
async fn miembro_extra(
    dir: &Path,
    i: usize,
    rpc: u16,
    inicial: &OutPoint,
    entorno: &[(&str, &str)],
    extra: &str,
) -> Atiende {
    let d = dir.display();
    let ini = inicial_txt(inicial);
    let comun = comun(dir);
    lanzar_con(
        env!("CARGO_BIN_EXE_quantic-l2-miembro"),
        dir,
        &format!("miembro-{i}"),
        entorno,
        |p| {
            format!(
                "[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{p}'\n\
                 rpc = 'http://127.0.0.1:{rpc}'\nrpc_usuario = 'm{i}'\n\
                 rpc_contrasena_archivo = '{d}/clave-rpc'\n[miembro]\ndatos = '{d}/datos-{i}'\n\
                 llave_archivo = '{d}/llave-{i}'\nclave_coordinador_archivo = '{d}/hmac-{i}'\n\
                 {comun}puente_inicial = '{ini}'\n{extra}"
            )
        },
    )
    .await
}

async fn coordinador(dir: &Path, rpc: u16, inicial: &OutPoint, urls: &[String]) -> Atiende {
    coordinador_con(dir, rpc, inicial, urls, &[]).await
}

async fn coordinador_con(
    dir: &Path,
    rpc: u16,
    inicial: &OutPoint,
    urls: &[String],
    entorno: &[(&str, &str)],
) -> Atiende {
    let d = dir.display();
    let ini = inicial_txt(inicial);
    let comun = comun(dir);
    let miembros: String = urls
        .iter()
        .enumerate()
        .map(|(i, u)| {
            format!("[[l2.miembros]]\nurl = '{u}'\nindice = {i}\nclave_archivo = '{d}/hmac-{i}'\n")
        })
        .collect();
    lanzar_con(
        env!("CARGO_BIN_EXE_quantic-l2-servicio"),
        dir,
        "coordinador",
        entorno,
        |p| {
            format!(
                "[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{p}'\n\
                 rpc = 'http://127.0.0.1:{rpc}'\nrpc_usuario = 'l2'\n\
                 rpc_contrasena_archivo = '{d}/clave-rpc'\n[l2]\ndatos = '{d}/datos'\n\
                 {comun}puente_inicial = '{ini}'\n{miembros}"
            )
        },
    )
    .await
}

async fn get(url: &str) -> Value {
    let r = cliente().get(url).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK, "{url}");
    r.json().await.unwrap()
}

async fn post(url: &str, cuerpo: String) -> (StatusCode, Value) {
    let r = cliente().post(url).body(cuerpo).send().await.unwrap();
    let s = r.status();
    (s, r.json().await.unwrap_or(Value::Null))
}

/// Una petición firmada con la clave del miembro `i`, como la haría un coordinador. Comprueba
/// la autenticación de la respuesta.
async fn pedir(url: &str, i: usize, ruta: &str, cuerpo: &[u8], hora: u64) -> (StatusCode, Value) {
    let c = clave(i);
    let cab = aut::pedido(&c, "POST", ruta, hora, cuerpo);
    let r = cliente()
        .post(format!("{url}{ruta}"))
        .header(aut::CABECERA, &cab)
        .body(cuerpo.to_vec())
        .send()
        .await
        .unwrap();
    let s = r.status();
    let a = r
        .headers()
        .get(aut::CABECERA)
        .map(|v| v.to_str().unwrap().to_string());
    let b = r.bytes().await.unwrap();
    if s != StatusCode::UNAUTHORIZED {
        aut::comprobar_respuesta(
            &c,
            &aut::mac_de(&cab).unwrap(),
            s.as_u16(),
            &b,
            a.as_deref(),
        )
        .unwrap();
    }
    (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn ahora() -> u64 {
    quantic_web::ahora()
}

/// Miembros falsos, en esta misma prueba: uno lento (responde después de que el coordinador
/// deja de esperar), uno que firma mal y uno que responde sin la autenticación correcta.
async fn falso(tipo: &'static str, indice: usize) -> (String, tokio::task::JoinHandle<()>) {
    use axum::{Router, body::Bytes, http::HeaderMap, routing::post as rpost};
    let escucha = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", escucha.local_addr().unwrap());
    let app = Router::new().route(
        "/firmar",
        rpost(move |h: HeaderMap, b: Bytes| async move {
            let c = clave(indice);
            let mac = aut::mac_de(h[aut::CABECERA].to_str().unwrap()).unwrap();
            let firma = Firma {
                indice,
                partes: vec![hex::encode([7u8; 64 + 4627 + 32 + 2592]); 2],
            };
            let cuerpo = serde_json::to_vec(&firma).unwrap();
            let _ = b;
            let autenticacion = match tipo {
                "lento" => {
                    tokio::time::sleep(Duration::from_secs(25)).await;
                    aut::respuesta(&c, &mac, 200, &cuerpo)
                }
                "firma_mala" => aut::respuesta(&c, &mac, 200, &cuerpo),
                _ => aut::respuesta(&clave(99), &mac, 200, &cuerpo),
            };
            ([(aut::CABECERA, autenticacion)], cuerpo)
        }),
    );
    let h = tokio::spawn(async move {
        let _ = axum::serve(escucha, app).await;
    });
    (url, h)
}

fn pago(de: u8, a: u8, monto: u64, nonce: u64, fed: &Hash48) -> Firmada {
    let tx = Tx::Transferencia {
        de: id(de),
        a: id(a),
        monto,
        tarifa: 1_000,
        nonce,
    };
    Firmada::firmar(tx, &llave(de), fed).unwrap()
}

fn hx(f: &Firmada) -> String {
    hex::encode(codigo::firmada_a_bytes(f))
}

fn lineas(log: &Path, que: &str) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .matches(que)
        .count()
}

/// Espera a que el miembro tenga publicado el lote `n`.
async fn al_dia(url: &str, n: u64) {
    let fin = Instant::now() + Duration::from_secs(30);
    while get(&format!("{url}/estado")).await["lote"] != json!(n) {
        assert!(Instant::now() < fin, "{url} no llegó al lote {n}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn miembros_separados_con_fallas_y_un_coordinador_malicioso() {
    let dir = Carpeta::new("todo");
    let usuarios: Vec<String> = std::iter::once("l2".to_string())
        .chain((0..15).map(|i| format!("m{i}")))
        .collect();
    let extra = format!(
        "rpcauth = [{}]\nrpcwhitelist = [{}]\ntxindex = true\n",
        usuarios
            .iter()
            .map(|u| format!("'{}'", rpcauth(u)))
            .collect::<Vec<_>>()
            .join(", "),
        usuarios
            .iter()
            .map(|u| format!("'{u}:{}'", METODOS.join(",")))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let n = Nodo::arrancar_libre(&quanticd(), &dir.0, puerto_libre(), &extra).await;
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let minero = c.texto(&c.direcciones()[0]).unwrap();
    let mut cartera = c;
    n.minar(110, &minero).await;
    let p = params();
    let fed = p.id();
    let mut pagar = async |compromiso: Hash48, monto: u64| {
        let a = address::encode(ChainParams::regtest().hrp, &compromiso).unwrap();
        let envio = cartera
            .preparar_envio(&n.rpc, &a, monto, None)
            .await
            .unwrap();
        cartera::enviar(&n.rpc, &envio).await.unwrap();
        let vout = envio
            .tx
            .outputs
            .iter()
            .position(|o| o.commitment == compromiso && o.value.0 == monto)
            .unwrap();
        OutPoint {
            txid: ids::txid(&envio.tx),
            vout: u32::try_from(vout).unwrap(),
        }
    };
    let inicial = pagar(p.compromiso_puente(), QTIC).await;
    n.minar(1, &minero).await;

    // Un miembro con dos llaves no arranca.
    let dos = format!("{}\n{}\n", hex::encode([1u8; 32]), hex::encode([2u8; 32]));
    privado(&dir.0.join("llave-dos"), &dos);
    let cfg_dos = dir.0.join("dos.toml");
    std::fs::write(
        &cfg_dos,
        format!(
            "[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{}'\nrpc = 'http://127.0.0.1:{}'\n\
             rpc_usuario = 'm0'\nrpc_contrasena_archivo = '{d}/clave-rpc'\n[miembro]\n\
             datos = '{d}/datos-dos'\nllave_archivo = '{d}/llave-dos'\n\
             clave_coordinador_archivo = '{d}/hmac-0'\n{}puente_inicial = '{}'\n",
            puerto_libre(),
            n.rpc_port,
            comun(&dir.0),
            inicial_txt(&inicial),
            d = dir.0.display()
        ),
    )
    .unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_quantic-l2-miembro"))
        .arg("--config")
        .arg(&cfg_dos)
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("exactamente una llave"));

    // 11 miembros de verdad (0 a 10). El 11 está caído, el 12 es lento, el 13 firma mal y el
    // 14 responde sin la autenticación correcta.
    let mut reales = Vec::new();
    for i in 0..11 {
        reales.push(miembro(&dir.0, i, n.rpc_port, &inicial).await);
    }
    let caido = format!("http://127.0.0.1:{}", puerto_libre());
    let (lento, _h1) = falso("lento", 12).await;
    let (firma_mala, _h2) = falso("firma_mala", 13).await;
    let (sin_aut, _h3) = falso("sin_aut", 14).await;
    let mut urls: Vec<String> = reales.iter().map(|m| m.url.clone()).collect();
    urls.extend([caido.clone(), lento, firma_mala, sin_aut]);
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    // El coordinador no tiene llaves: no hay archivo de firmantes en su configuración.
    let cfg = std::fs::read_to_string(dir.0.join("coordinador.toml")).unwrap();
    assert!(!cfg.contains("firmantes_archivo") && !cfg.contains("llave-"));

    // Depósito y barrido: lote 0, con 11 firmas válidas de 15.
    let origen = pagar(p.compromiso_deposito(&id(201)), 3 * QTIC).await;
    n.minar(1, &minero).await;
    let dep = json!({ "origen": inicial_txt(&origen), "cuenta": hex::encode(id(201).0) });
    let (st, v) = post(&format!("{}/deposito", s.url), dep.to_string()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let t0 = Instant::now();
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(0)), "{v}");
    assert!(t0.elapsed() >= Duration::from_secs(19), "esperó al lento");
    assert_eq!(lineas(&s.log, "miembro 13: firma inválida"), 1);
    assert_eq!(
        lineas(&s.log, "miembro 14: respuesta con autenticación inválida"),
        1
    );
    assert!(lineas(&s.log, "miembro 11:") >= 1 && lineas(&s.log, "miembro 12:") >= 1);
    n.minar(1, &minero).await;
    for m in &reales {
        al_dia(&m.url, 0).await;
    }
    // El depósito barrido sale de la lista al publicar (no espera al lote siguiente).
    assert_eq!(get(&format!("{}/estado", s.url)).await["depositos"], 0);
    // Ese depósito ya está barrido (y sin acreditar): registrarlo otra vez no vale.
    let (st, v) = post(&format!("{}/deposito", s.url), dep.to_string()).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(
        v["error"].as_str().unwrap().contains("ya está registrado"),
        "{v}"
    );
    // Cada miembro guarda y sirve el mismo lote que el coordinador (D7), con el mismo estado.
    let e = get(&format!("{}/estado", s.url)).await;
    let l0 = get(&format!("{}/lote/0", s.url)).await;
    for m in &reales {
        assert_eq!(get(&format!("{}/lote/0", m.url)).await["hex"], l0["hex"]);
        assert_eq!(
            get(&format!("{}/estado", m.url)).await["raiz_estado"],
            e["raiz_estado"]
        );
    }

    // Sin el lento, para no esperar 20 s en cada lote: se rearranca el coordinador con el 12
    // caído también.
    drop(s);
    urls[12] = caido.clone();
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    n.minar(29, &minero).await;
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(1)), "{v}");
    n.minar(1, &minero).await;
    for m in &reales {
        al_dia(&m.url, 1).await;
    }

    // Con 10 miembros no se publica nada.
    let t1 = pago(201, 202, QTIC, 0, &fed);
    assert_eq!(
        post(&format!("{}/tx", s.url), hx(&t1)).await.0,
        StatusCode::OK
    );
    let diez = reales.pop().unwrap();
    drop(diez);
    // Con la tasa elegida entre las mínimas de los miembros (`docs/l2/federada.md` § 12), el
    // coordinador no propone si responden menos de `k`. Para que haya propuesta y solo 10
    // firmas, el miembro 10 vuelve, da su tasa y se queda parado al pedirle la firma.
    let diez = miembro_con(
        &dir.0,
        10,
        n.rpc_port,
        &inicial,
        &[("QUANTIC_L2_PRUEBA_PARAR", "al-firmar")],
    )
    .await;
    urls[10] = diez.url.clone();
    drop(s);
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert!(lineas(&s.log, "solo 10 firmas válidas") >= 1);
    esperar_log(&diez.log, "parado en al-firmar", 10).await;
    drop(diez);
    let e = get(&format!("{}/estado", s.url)).await;
    assert_eq!(
        (e["lote"].clone(), e["pendientes"].clone()),
        (json!(1), json!(1))
    );
    assert_eq!(n.rpc("getmempoolinfo", vec![]).await["size"], 0);
    assert!(!dir.0.join("datos/lotes/00000002.bin").exists());

    // Vuelve el miembro 10 (misma carpeta): se publica el lote 2, el mismo que se propuso,
    // aunque entre tanto llegó otra transacción, que queda pendiente para el siguiente.
    let propuesto = std::fs::read(dir.0.join("datos/propuesta.json")).unwrap();
    let t1b = pago(201, 205, QTIC / 10, 1, &fed);
    assert_eq!(
        post(&format!("{}/tx", s.url), hx(&t1b)).await.0,
        StatusCode::OK
    );
    reales.push(miembro(&dir.0, 10, n.rpc_port, &inicial).await);
    urls[10] = reales[10].url.clone();
    // Y entra el miembro 11, que no tiene ningún lote: responde que le faltan desde el 0, el
    // coordinador se los manda (los verifica con su nodo) y después firma.
    let atrasado = miembro(&dir.0, 11, n.rpc_port, &inicial).await;
    assert_eq!(
        get(&format!("{}/estado", atrasado.url)).await["lote"],
        Value::Null
    );
    urls[11] = atrasado.url.clone();
    drop(s);
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(2)), "{v}");
    let pide: PideFirma = serde_json::from_slice(&propuesto).unwrap();
    let pub2 = codigo::publicacion_de_bytes(
        &std::fs::read(dir.0.join("datos/lotes/00000002.bin")).unwrap(),
    )
    .unwrap();
    let mut sin_testigos = pub2.tx.clone();
    for e in &mut sin_testigos.inputs {
        e.witness = Default::default();
    }
    assert_eq!(pide.tx, hex::encode(sin_testigos.to_bytes()));
    assert_eq!(pub2.lote.txs, vec![t1.clone()]);
    assert!(!dir.0.join("datos/propuesta.json").exists());
    let e = get(&format!("{}/estado", s.url)).await;
    assert_eq!(
        (e["pendientes"].clone(), e["depositos"].clone()),
        (json!(1), json!(0))
    );
    n.minar(1, &minero).await;
    for m in &reales {
        al_dia(&m.url, 2).await;
    }
    al_dia(&atrasado.url, 2).await;
    for dice in [
        "lote 0 publicado y verificado",
        "lote 1 publicado y verificado",
        "lote 2 firmado",
    ] {
        assert_eq!(lineas(&atrasado.log, dice), 1, "{dice}");
    }
    assert_eq!(
        get(&format!("{}/estado", atrasado.url)).await["raiz_estado"],
        get(&format!("{}/estado", s.url)).await["raiz_estado"]
    );
    // Sale otra vez, para que en lo que sigue queden 11 miembros de verdad.
    drop(atrasado);
    urls[11] = caido.clone();

    // Coordinador malicioso, con la clave del miembro 0. Arma sus propias propuestas para el
    // lote 3 sobre el mismo estado.
    let h = PorRpc(&n.rpc);
    let mut propio = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
    for k in 0..3 {
        let b = std::fs::read(dir.0.join(format!("datos/lotes/{k:08}.bin"))).unwrap();
        propio
            .reaplicar(&codigo::publicacion_de_bytes(&b).unwrap(), &h)
            .unwrap();
    }
    let tasa = Cartera::tasa_minima(&n.rpc).await.unwrap();
    let pedido = |txs: Vec<Firmada>| {
        let prop = propio.proponer(txs.clone(), &[], &h, tasa).unwrap();
        (
            PideFirma {
                lote: 3,
                tasa,
                txs: txs.iter().map(hx).collect(),
                barrer: vec![],
                tx: hex::encode(prop.gasto.tx.to_bytes()),
            },
            prop,
        )
    };
    let (pa, prop_a) = pedido(vec![pago(201, 203, QTIC / 10, 1, &fed)]);
    let (pb, _) = pedido(vec![pago(201, 204, QTIC / 10, 1, &fed)]);
    let m0 = reales[0].url.clone();
    let cuerpo = |p: &PideFirma| serde_json::to_vec(p).unwrap();
    let pk0 = llave(1).public();

    // Sin autenticación, con otra clave o fuera de hora: 401.
    let (st, _) = post(
        &format!("{m0}/firmar"),
        String::from_utf8(cuerpo(&pa)).unwrap(),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(
        pedir(&m0, 1, "/firmar", &cuerpo(&pa), ahora()).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        pedir(&m0, 0, "/firmar", &cuerpo(&pa), ahora() - 120)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );

    // Un lote inválido: una transacción sin saldo, o una con la firma de otro.
    let sin_saldo = PideFirma {
        txs: vec![hx(&pago(201, 203, 50 * QTIC, 1, &fed))],
        ..pa.clone()
    };
    let mut ajena = pago(201, 203, QTIC / 10, 1, &fed);
    ajena.firma = pago(203, 201, QTIC / 10, 0, &fed).firma;
    let firma_ajena = PideFirma {
        txs: vec![hx(&ajena)],
        ..pa.clone()
    };
    for malo in [&sin_saldo, &firma_ajena] {
        let (st, v) = pedir(&m0, 0, "/firmar", &cuerpo(malo), ahora()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
        assert!(
            v["error"].as_str().unwrap().contains("no vale para mí"),
            "{v}"
        );
    }
    // Una transacción que no es la que sale del lote, una tasa fuera de lo aceptado, o un
    // número que no es el siguiente.
    let otra_tx = PideFirma {
        tx: pb.tx.clone(),
        ..pa.clone()
    };
    let (st, v) = pedir(&m0, 0, "/firmar", &cuerpo(&otra_tx), ahora()).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert!(v["error"].as_str().unwrap().contains("no la firmo"), "{v}");
    // El máximo es el doble de la mínima o el tope absoluto, lo que sea mayor (§ 12).
    let maxima = tasa_maxima(tasa, TASA_TOPE_POR_DEFECTO);
    for t in [maxima + 1, maxima * 2, tasa - 1] {
        let fuera = PideFirma {
            tasa: t,
            ..pa.clone()
        };
        let (st, v) = pedir(&m0, 0, "/firmar", &cuerpo(&fuera), ahora()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{t}: {v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .contains("fuera de lo aceptado"),
            "{t}: {v}"
        );
    }
    // Justo el máximo, sí (con el miembro 1, para no comprometer al 0).
    let t_doble = pago(201, 203, QTIC / 10, 1, &fed);
    let doble = propio
        .proponer(vec![t_doble.clone()], &[], &h, maxima)
        .unwrap();
    let p_doble = PideFirma {
        tasa: maxima,
        txs: vec![hx(&t_doble)],
        tx: hex::encode(doble.gasto.tx.to_bytes()),
        ..pa.clone()
    };
    let (st, v) = pedir(&reales[1].url, 1, "/firmar", &cuerpo(&p_doble), ahora()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let f: Firma = serde_json::from_value(v).unwrap();
    let partes = f.partes.iter().map(|p| hex::decode(p).unwrap()).collect();
    doble
        .gasto
        .comprobar_firma(&llave(2).public(), &(f.indice, partes))
        .unwrap();
    for (lote, dice) in [(2, "ya se publicó"), (4, "falta_desde")] {
        let (st, v) = pedir(
            &m0,
            0,
            "/firmar",
            &cuerpo(&PideFirma { lote, ..pa.clone() }),
            ahora(),
        )
        .await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert!(v.to_string().contains(dice), "{v}");
    }

    // El lote A se firma (y la firma vale); el B, con el mismo número, no.
    let (st, v) = pedir(&m0, 0, "/firmar", &cuerpo(&pa), ahora()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let f: Firma = serde_json::from_value(v).unwrap();
    let f = (
        f.indice,
        f.partes.iter().map(|p| hex::decode(p).unwrap()).collect(),
    );
    prop_a.gasto.comprobar_firma(&pk0, &f).unwrap();
    let (st, v) = pedir(&m0, 0, "/firmar", &cuerpo(&pb), ahora()).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["error"].as_str().unwrap().contains("no firmo dos"), "{v}");

    // Tampoco después de reiniciarse.
    let viejo = reales.remove(0);
    drop(viejo);
    let m0 = miembro(&dir.0, 0, n.rpc_port, &inicial).await;
    let (st, v) = pedir(&m0.url, 0, "/firmar", &cuerpo(&pb), ahora()).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert_eq!(get(&format!("{}/estado", m0.url)).await["firmados"], 4);
    // El mismo A, sí: es la misma firma de antes.
    assert_eq!(
        pedir(&m0.url, 0, "/firmar", &cuerpo(&pa), ahora()).await.0,
        StatusCode::OK
    );

    // No avanza con un lote que su nodo no conoce, aunque traiga las firmas de todos.
    let firmas: Vec<_> = (1..=11)
        .map(|k| prop_a.gasto.firmar(&llave(k)).unwrap())
        .collect();
    let tx = prop_a.gasto.completar(&firmas).unwrap();
    let publicacion = prop_a.publicacion(tx);
    let b = hex::encode(codigo::publicacion_a_bytes(&publicacion));
    let (st, v) = pedir(&m0.url, 0, "/publicado", b.as_bytes(), ahora()).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(v["error"].as_str().unwrap().contains("no conoce"), "{v}");
    assert_eq!(get(&format!("{}/estado", m0.url)).await["lote"], 2);
    assert_eq!(
        pedir(&m0.url, 0, "/publicado", b"zz", ahora()).await.0,
        StatusCode::BAD_REQUEST
    );
    // Un lote que ya tiene, otra vez: bien. Otro con ese número, o uno más adelante: no.
    let b0 = std::fs::read(dir.0.join("datos/lotes/00000000.bin")).unwrap();
    let (st, v) = pedir(
        &m0.url,
        0,
        "/publicado",
        hex::encode(&b0).as_bytes(),
        ahora(),
    )
    .await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(0)), "{v}");
    let mut otro0 = codigo::publicacion_de_bytes(&b0).unwrap();
    otro0.barridos.clear();
    let otro0 = hex::encode(codigo::publicacion_a_bytes(&otro0));
    let (st, v) = pedir(&m0.url, 0, "/publicado", otro0.as_bytes(), ahora()).await;
    assert_eq!(st, StatusCode::CONFLICT, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("ya tengo otro lote 0"),
        "{v}"
    );
    let mut futuro = publicacion.clone();
    futuro.lote.encabezado.numero = 4;
    let futuro = hex::encode(codigo::publicacion_a_bytes(&futuro));
    let (st, v) = pedir(&m0.url, 0, "/publicado", futuro.as_bytes(), ahora()).await;
    assert_eq!(
        (st, v["falta_desde"].clone()),
        (StatusCode::CONFLICT, json!(3)),
        "{v}"
    );
    // El tope del cuerpo es de 24 MiB: con 2 MiB llega a la autenticación; con 25, no.
    let r = cliente()
        .post(format!("{}/firmar", m0.url))
        .body(vec![b'a'; 2 << 20])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = cliente()
        .post(format!("{}/firmar", m0.url))
        .body(vec![b'a'; 25 << 20])
        .send()
        .await;
    assert!(r.is_err() || r.unwrap().status() == StatusCode::PAYLOAD_TOO_LARGE);

    // Y el coordinador honesto, con el miembro 0 ya comprometido con A, no reúne 11 firmas
    // para otro lote 3: no se publica nada.
    drop(s);
    urls[0] = m0.url.clone();
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    // (t1b sigue pendiente: el lote 3 del coordinador la lleva.)
    assert_eq!(get(&format!("{}/estado", s.url)).await["pendientes"], 1);
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert!(lineas(&s.log, "miembro 0 no firma: 409") >= 1);
    assert_eq!(get(&format!("{}/estado", s.url)).await["lote"], 2);
    assert_eq!(n.rpc("getmempoolinfo", vec![]).await["size"], 0);

    // El miembro lee los lotes de a uno al arrancar, con las mismas comprobaciones: con un lote
    // dañado, uno que falta o dos cambiados de lugar, no arranca. Con una copia sin tocar,
    // arranca con el mismo estado.
    let antes = get(&format!("{}/estado", m0.url)).await;
    drop(m0);
    let cfg = std::fs::read_to_string(dir.0.join("miembro-0.toml")).unwrap();
    let suyos = dir.0.join("datos-0");
    for (caso, dice) in [
        ("danado", "lote 2 mal formado"),
        ("falta", "faltan lotes"),
        ("desordenado", "no se puede volver a aplicar"),
    ] {
        let datos = dir.0.join(format!("datos-{caso}"));
        copiar(&suyos, &datos);
        let lote = |k: u64| datos.join("lotes").join(format!("{k:08}.bin"));
        match caso {
            "danado" => {
                let mut b = std::fs::read(lote(2)).unwrap();
                b.truncate(b.len() / 2);
                std::fs::write(lote(2), b).unwrap();
            }
            "falta" => std::fs::remove_file(lote(1)).unwrap(),
            _ => {
                let (uno, dos) = (
                    std::fs::read(lote(1)).unwrap(),
                    std::fs::read(lote(2)).unwrap(),
                );
                std::fs::write(lote(1), dos).unwrap();
                std::fs::write(lote(2), uno).unwrap();
            }
        }
        let t = no_arranca(
            env!("CARGO_BIN_EXE_quantic-l2-miembro"),
            &dir.0,
            &format!("miembro-{caso}"),
            &cfg.replace("datos-0'", &format!("datos-{caso}'")),
        );
        assert!(t.contains(dice), "{caso}: {t}");
    }
    copiar(&suyos, &dir.0.join("datos-copia"));
    let otro = lanzar_con(
        env!("CARGO_BIN_EXE_quantic-l2-miembro"),
        &dir.0,
        "miembro-copia",
        &[],
        |p| {
            let viejo = cfg.lines().find(|l| l.starts_with("escuchar")).unwrap();
            cfg.replace("datos-0'", "datos-copia'")
                .replace(viejo, &format!("escuchar = '127.0.0.1:{p}'"))
        },
    )
    .await;
    assert_eq!(get(&format!("{}/estado", otro.url)).await, antes);
}

/// Copia una carpeta entera, con sus permisos.
fn copiar(de: &Path, a: &Path) {
    std::fs::create_dir_all(a).unwrap();
    for e in std::fs::read_dir(de).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copiar(&e.path(), &a.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), a.join(e.file_name())).unwrap();
        }
    }
}

/// Lanza `bin` con la configuración `cfg` y espera que termine solo, antes de 60 s y sin
/// éxito: devuelve lo que escribió.
fn no_arranca(bin: &str, dir: &Path, nombre: &str, cfg: &str) -> String {
    let ruta = dir.join(format!("{nombre}.toml"));
    std::fs::write(&ruta, cfg).unwrap();
    let log = dir.join(format!("{nombre}.log"));
    let salida = std::fs::File::create(&log).unwrap();
    let mut hijo = Proceso(
        Command::new(bin)
            .arg("--config")
            .arg(&ruta)
            .stdout(salida.try_clone().unwrap())
            .stderr(salida)
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let fin = Instant::now() + Duration::from_secs(60);
    let estado = loop {
        if let Some(e) = hijo.0.try_wait().unwrap() {
            break e;
        }
        assert!(Instant::now() < fin, "{nombre} sigue en marcha");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(!estado.success(), "{nombre} terminó bien");
    std::fs::read_to_string(&log).unwrap()
}

/// Con lotes ya firmes (más de 21 bloques encima), el coordinador los olvida de la memoria y,
/// para poner al día a un miembro, los lee del disco por su número. Un miembro al que le falta
/// uno y otro que empieza de cero se ponen al día y firman, y hacen falta para llegar a `k`. Si
/// falta un lote en el disco, ese miembro no se da por puesto al día y no se publica nada.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn miembros_atrasados_con_lotes_ya_olvidados() {
    let dir = Carpeta::new("olvidados");
    let usuarios: Vec<String> = std::iter::once("l2".to_string())
        .chain((0..15).map(|i| format!("m{i}")))
        .collect();
    let extra = format!(
        "rpcauth = [{}]\nrpcwhitelist = [{}]\ntxindex = true\n",
        usuarios
            .iter()
            .map(|u| format!("'{}'", rpcauth(u)))
            .collect::<Vec<_>>()
            .join(", "),
        usuarios
            .iter()
            .map(|u| format!("'{u}:{}'", METODOS.join(",")))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let n = Nodo::arrancar_libre(&quanticd(), &dir.0, puerto_libre(), &extra).await;
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let minero = c.texto(&c.direcciones()[0]).unwrap();
    let mut cartera = c;
    n.minar(110, &minero).await;
    let p = params();
    let fed = p.id();
    let mut pagar = async |compromiso: Hash48, monto: u64| {
        let a = address::encode(ChainParams::regtest().hrp, &compromiso).unwrap();
        let envio = cartera
            .preparar_envio(&n.rpc, &a, monto, None)
            .await
            .unwrap();
        cartera::enviar(&n.rpc, &envio).await.unwrap();
        let vout = envio
            .tx
            .outputs
            .iter()
            .position(|o| o.commitment == compromiso && o.value.0 == monto)
            .unwrap();
        OutPoint {
            txid: ids::txid(&envio.tx),
            vout: u32::try_from(vout).unwrap(),
        }
    };
    let inicial = pagar(p.compromiso_puente(), QTIC).await;
    n.minar(1, &minero).await;

    // 12 miembros (0 a 11); el 12 todavía no existe.
    let mut reales = Vec::new();
    for i in 0..12 {
        reales.push(Some(miembro(&dir.0, i, n.rpc_port, &inicial).await));
    }
    let caido = format!("http://127.0.0.1:{}", puerto_libre());
    let mut urls: Vec<String> = reales
        .iter()
        .map(|m| m.as_ref().unwrap().url.clone())
        .collect();
    urls.push(caido.clone());
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;

    // Lote 0 (barrido), con los 12.
    let origen = pagar(p.compromiso_deposito(&id(201)), 3 * QTIC).await;
    n.minar(1, &minero).await;
    let dep = json!({ "origen": inicial_txt(&origen), "cuenta": hex::encode(id(201).0) });
    assert_eq!(
        post(&format!("{}/deposito", s.url), dep.to_string())
            .await
            .0,
        StatusCode::OK
    );
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(0)), "{v}");
    n.minar(1, &minero).await;
    for m in reales.iter().flatten() {
        al_dia(&m.url, 0).await;
    }

    // Lote 1 (crédito), sin el 11: se lo pierde.
    reales[11] = None;
    urls[11] = caido.clone();
    drop(s);
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    n.minar(29, &minero).await;
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(1)), "{v}");
    n.minar(1, &minero).await;
    for m in reales.iter().flatten() {
        al_dia(&m.url, 1).await;
    }

    // 21 bloques más: los dos lotes son firmes y, al arrancar, el coordinador los olvida.
    n.minar(21, &minero).await;
    // Vuelve el 11 (con el lote 0) y entra el 12, de cero. Se van el 9 y el 10: sin el 11 y
    // el 12 no hay 11 firmas.
    for j in [9, 10] {
        reales[j] = None;
        urls[j] = caido.clone();
    }
    let once = miembro(&dir.0, 11, n.rpc_port, &inicial).await;
    let doce = miembro(&dir.0, 12, n.rpc_port, &inicial).await;
    assert_eq!(get(&format!("{}/estado", once.url)).await["lote"], 0);
    assert_eq!(
        get(&format!("{}/estado", doce.url)).await["lote"],
        Value::Null
    );
    urls[11] = once.url.clone();
    urls[12] = doce.url.clone();
    drop(s);
    let s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    let e = get(&format!("{}/estado", s.url)).await;
    assert_eq!(
        (e["lote"].clone(), e["lotes_en_vuelo"].clone()),
        (json!(1), json!(0)),
        "{e}"
    );
    let t = pago(201, 202, QTIC, 0, &fed);
    assert_eq!(
        post(&format!("{}/tx", s.url), hx(&t)).await.0,
        StatusCode::OK
    );

    // Falta el lote 0 en el disco del coordinador: el 12 no se da por puesto al día y no se
    // publica nada.
    let lotes = dir.0.join("datos/lotes");
    std::fs::rename(lotes.join("00000000.bin"), dir.0.join("lote-0-apartado")).unwrap();
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert!(!lotes.join("00000002.bin").exists());
    assert_eq!(lineas(&s.log, "falta el lote 0 en el disco"), 1);
    assert_eq!(
        get(&format!("{}/estado", doce.url)).await["lote"],
        Value::Null
    );
    assert_eq!(lineas(&doce.log, "firmado"), 0);
    // El 11, que solo necesitaba el lote 1, sí se puso al día y firmó.
    assert_eq!(lineas(&once.log, "lote 2 firmado"), 1);

    // Con el lote de vuelta: los dos se ponen al día, firman y se publica el lote 2.
    std::fs::rename(dir.0.join("lote-0-apartado"), lotes.join("00000000.bin")).unwrap();
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(2)), "{v}");
    for dice in [
        "lote 0 publicado y verificado",
        "lote 1 publicado y verificado",
        "lote 2 firmado",
    ] {
        assert_eq!(lineas(&doce.log, dice), 1, "{dice}");
    }
    assert_eq!(lineas(&once.log, "lote 1 publicado y verificado"), 1);
    n.minar(1, &minero).await;
    al_dia(&once.url, 2).await;
    al_dia(&doce.url, 2).await;
    let raiz = get(&format!("{}/estado", s.url)).await["raiz_estado"].clone();
    for m in reales.iter().flatten().chain([&once, &doce]) {
        al_dia(&m.url, 2).await;
        assert_eq!(get(&format!("{}/estado", m.url)).await["raiz_estado"], raiz);
    }
}

// --- Reemplazo por tarifa del mismo lote (docs/l2/federada.md § 11, salida D) ---

/// Usuarios RPC del coordinador y de los 15 miembros, con `txindex`.
fn extra_rpc() -> String {
    let usuarios: Vec<String> = std::iter::once("l2".to_string())
        .chain((0..15).map(|i| format!("m{i}")))
        .collect();
    format!(
        "rpcauth = [{}]\nrpcwhitelist = [{}]\ntxindex = true\n",
        usuarios
            .iter()
            .map(|u| format!("'{}'", rpcauth(u)))
            .collect::<Vec<_>>()
            .join(", "),
        usuarios
            .iter()
            .map(|u| format!("'{u}:{}'", METODOS.join(",")))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn firmados(dir: &Path, i: usize) -> String {
    std::fs::read_to_string(dir.join(format!("datos-{i}/firmados.reg"))).unwrap()
}

fn urls_de(m: &[Option<Atiende>], caido: &str) -> Vec<String> {
    m.iter()
        .map(|a| a.as_ref().map_or(caido.to_string(), |a| a.url.clone()))
        .collect()
}

/// Espera a que `log` diga `que`.
async fn esperar_log(log: &Path, que: &str, segundos: u64) {
    let fin = Instant::now() + Duration::from_secs(segundos);
    while lineas(log, que) == 0 {
        assert!(
            Instant::now() < fin,
            "{} no dijo «{que}»:\n{}",
            log.display(),
            std::fs::read_to_string(log).unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// `/armar` sin esperar la respuesta: el coordinador se queda parado en un punto de prueba.
fn armar_en_segundo_plano(url: &str) {
    let u = format!("{url}/armar");
    tokio::spawn(async move {
        let _ = cliente().post(u).body(String::new()).send().await;
    });
}

async fn en_mempool(n: &Nodo, txid: &str) -> bool {
    n.rpc
        .call("getrawtransaction", vec![json!(txid), json!(true)])
        .await
        .is_ok_and(|v| v["in_mempool"] == json!(true))
}

/// El txid de la transacción de la publicación que sirve `url` para el lote `k`.
async fn txid_del_lote(url: &str, k: u64) -> String {
    let l = get(&format!("{url}/lote/{k}")).await;
    let b = hex::decode(l["hex"].as_str().unwrap()).unwrap();
    hex::encode(ids::txid(&codigo::publicacion_de_bytes(&b).unwrap().tx).0)
}

/// Llena las mempools (de 1 MiB) con `txs` y mina en `en` hasta vaciar la suya: la tasa mínima
/// queda arriba (baja con una vida media de 360 bloques).
async fn subir_tasa(red: &Red, en: usize, cuales: &[usize], txs: &[Lista], minero: &str) -> u64 {
    let n = &red.nodos[en];
    let antes = Cartera::tasa_minima(&n.rpc).await.unwrap();
    for l in txs {
        let _ = n.rpc.call("sendrawtransaction", vec![json!(l.hex)]).await;
    }
    let llena = Cartera::tasa_minima(&n.rpc).await.unwrap();
    assert!(llena > antes, "la tasa no subió: {antes} → {llena}");
    while n.rpc("getmempoolinfo", vec![]).await["size"] != json!(0) {
        red.minar(en, 1, minero, cuales).await;
    }
    Cartera::tasa_minima(&n.rpc).await.unwrap()
}

/// Sube la tasa con una propuesta guardada y con un lote publicado: sale otra versión del mismo
/// lote, con SIGKILL al coordinador y a miembros en cada paso. Un reemplazo con otra raíz, otro
/// retiro u otra salida puente se rechaza. El lote siguiente espera a que el reemplazado sea
/// firme. Tras una reorganización se confirma la versión vieja, y coordinador y miembros la
/// siguen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reemplazo_por_tarifa_del_mismo_lote() {
    let dir = Carpeta::new("reemplazo");
    let extra = format!("{}mempool_mb = 1\n", extra_rpc());
    let q = quanticd();
    let red = Red::arrancar(q.to_str().unwrap(), "l2-reemplazo", &extra).await;
    let todos = [0, 1, 2, 3];
    let n = &red.nodos[0];
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let minero = c.texto(&c.direcciones()[0]).unwrap();
    let mut cartera = c;
    // Monedas para llenar las mempools dos veces. `fondear` usa las primeras coinbase, así que
    // va antes de minar para la cartera.
    let mut f = Firmante::new(Cuenta::quantic());
    let mut monedas = f.fondear(&red, 500).await;
    red.minar(0, 110, &minero, &todos).await;
    let tanda1 = f.preparar(n, &plan_fijo(220, 1, 1, 40), &mut monedas).await;
    // La segunda subida pasa del tope de los miembros (64, § 12): con toda la red en 120, la
    // L2 sigue, porque cada miembro firma hasta el doble de su mínima.
    let tanda2 = f
        .preparar(n, &plan_fijo(220, 1, 1, 120), &mut monedas)
        .await;
    let p = params();
    let fed = p.id();
    let mut pagar = async |compromiso: Hash48, monto: u64| {
        let a = address::encode(ChainParams::regtest().hrp, &compromiso).unwrap();
        let envio = cartera
            .preparar_envio(&n.rpc, &a, monto, None)
            .await
            .unwrap();
        cartera::enviar(&n.rpc, &envio).await.unwrap();
        let vout = envio
            .tx
            .outputs
            .iter()
            .position(|o| o.commitment == compromiso && o.value.0 == monto)
            .unwrap();
        OutPoint {
            txid: ids::txid(&envio.tx),
            vout: u32::try_from(vout).unwrap(),
        }
    };
    // Un bloque después de cada pago: la cartera no sigue lo que gastó en la mempool, y dos
    // pagos seguidos podrían gastar la misma moneda (full-RBF se quedaría con el segundo).
    let inicial = pagar(p.compromiso_puente(), QTIC).await;
    red.minar(0, 1, &minero, &todos).await;
    let origen = pagar(p.compromiso_deposito(&id(201)), 3 * QTIC).await;
    red.minar(0, 1, &minero, &todos).await;

    let caido = format!("http://127.0.0.1:{}", puerto_libre());
    let mut ms: Vec<Option<Atiende>> = Vec::new();
    for i in 0..15 {
        ms.push(Some(miembro(&dir.0, i, n.rpc_port, &inicial).await));
    }
    let mut s = coordinador(&dir.0, n.rpc_port, &inicial, &urls_de(&ms, &caido)).await;
    let dep = |o: &OutPoint, k: u8| {
        json!({ "origen": inicial_txt(o), "cuenta": hex::encode(id(k).0) }).to_string()
    };
    let (st, v) = post(&format!("{}/deposito", s.url), dep(&origen, 201)).await;
    assert_eq!(st, StatusCode::OK, "{v}");

    // 1. El lote 0 queda propuesto a la tasa de ahora: el coordinador muere (SIGKILL) justo
    //    después de guardar la propuesta, antes de pedir firmas. (Con menos de `k` miembros no
    //    se propone nada, § 12, así que la propuesta guardada sale de un corte.)
    drop(s);
    s = coordinador_con(
        &dir.0,
        n.rpc_port,
        &inicial,
        &urls_de(&ms, &caido),
        &[("QUANTIC_L2_PRUEBA_PARAR", "propuesta-nueva")],
    )
    .await;
    armar_en_segundo_plano(&s.url);
    esperar_log(&s.log, "parado en propuesta-nueva", 120).await;
    let leer_propuesta = || -> PideFirma {
        serde_json::from_slice(&std::fs::read(dir.0.join("datos/propuesta.json")).unwrap()).unwrap()
    };
    let v1 = leer_propuesta();
    assert_eq!(v1.lote, 0);
    for i in 0..15 {
        assert_eq!(
            firmados(&dir.0, i).matches("w 0 ").count(),
            0,
            "miembro {i}"
        );
    }

    // 2. Sube la tasa: la propuesta guardada ya no entraría en la mempool.
    let tasa = subir_tasa(&red, 0, &todos, &tanda1, &minero).await;
    assert!(tasa > v1.tasa, "{} → {tasa}", v1.tasa);

    // 3. El coordinador pide otra versión del mismo lote; se lo mata con SIGKILL después de
    //    anotar las versiones, después de guardar la propuesta nueva y después de juntar las
    //    firmas, y cada vez sigue donde quedó.
    let urls = urls_de(&ms, &caido);
    for etapa in ["versiones", "propuesta", "firmas"] {
        drop(s);
        s = coordinador_con(
            &dir.0,
            n.rpc_port,
            &inicial,
            &urls,
            &[("QUANTIC_L2_PRUEBA_PARAR", etapa)],
        )
        .await;
        armar_en_segundo_plano(&s.url);
        esperar_log(&s.log, &format!("parado en {etapa}"), 120).await;
        assert!(
            !dir.0.join("datos/lotes/00000000.bin").exists(),
            "no se publicó nada antes de {etapa}"
        );
    }
    drop(s);
    s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(0)), "{v}");
    let e = get(&format!("{}/estado", s.url)).await;
    // La primera vuelta anotó la versión 2 y se cortó antes de pedirla; la segunda, la 3.
    assert_eq!(e["versiones"]["cuantas"], 3, "{e}");
    assert_eq!(e["versiones"]["publicadas"], 1, "{e}");
    red.minar(0, 1, &minero, &todos).await;
    let tx0 = txid_del_lote(&s.url, 0).await;
    for (i, m) in ms.iter().enumerate() {
        let m = m.as_ref().unwrap();
        al_dia(&m.url, 0).await;
        assert_eq!(txid_del_lote(&m.url, 0).await, tx0, "miembro {i}");
        // Nadie firmó la versión 1 (se cortó antes) ni la 2 (se cortó antes de pedirla).
        let k = firmados(&dir.0, i).matches("w 0 ").count();
        assert_eq!(k, 1, "miembro {i}");
    }

    // 5. El lote 1 espera a que el 0 sea firme: con un depósito por barrer, no se arma. (Un
    //    barrido solo empieza con menos de T_D − C_dep − 21 = 9 confirmaciones, así que ese
    //    depósito se descarta mientras tanto, y el lote 1 barre otro nuevo.)
    let otro = pagar(p.compromiso_deposito(&id(202)), 2 * QTIC).await;
    red.minar(0, 1, &minero, &todos).await;
    let (st, v) = post(&format!("{}/deposito", s.url), dep(&otro, 202)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!(
        (st, v["lote"].clone()),
        (StatusCode::OK, Value::Null),
        "{v}"
    );
    assert_eq!(get(&format!("{}/estado", s.url)).await["depositos"], 1);
    red.minar(0, 21, &minero, &todos).await;
    let nuevo = pagar(p.compromiso_deposito(&id(205)), 5 * QTIC).await;
    red.minar(0, 1, &minero, &todos).await;
    // Y otro, sin registrar, para el paso 7.
    let tercero = pagar(p.compromiso_deposito(&id(204)), 5 * QTIC).await;
    red.minar(0, 1, &minero, &todos).await;
    let (st, v) = post(&format!("{}/deposito", s.url), dep(&nuevo, 205)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!(
        (st, v["lote"].clone()),
        (StatusCode::OK, json!(1)),
        "{v}\n{}\n{}",
        get(&format!("{}/estado", s.url)).await,
        std::fs::read_to_string(&s.log).unwrap_or_default()
    );
    assert!(get(&format!("{}/estado", s.url)).await["versiones"].is_null());
    let tx_a = v["txid"].as_str().unwrap().to_string();
    for m in &ms {
        al_dia(&m.as_ref().unwrap().url, 1).await;
    }
    // La versión A del lote 1 llega a las cuatro mempools, y la red se parte.
    for k in todos {
        let fin = Instant::now() + Duration::from_secs(60);
        while !en_mempool(&red.nodos[k], &tx_a).await {
            assert!(Instant::now() < fin, "n{k} no tiene el lote 1");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    red.partir().await;

    // 6. En n0 y n1 sube la tasa y el lote 1 sale de la mempool. El miembro 0 se para después
    //    de anotar la versión nueva y el 1 después de guardarla (SIGKILL a los dos); el
    //    coordinador, después de guardarla en disco y antes de mandarla.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let tasa = subir_tasa(&red, 0, &[0, 1], &tanda2, &minero).await;
    assert!(
        !en_mempool(n, &tx_a).await,
        "el lote 1 sigue en la mempool de n0"
    );

    // 7. Con el lote 1 fuera de la mempool, otra versión con otra raíz (barre otro depósito),
    //    con otro retiro o con otra salida puente no se firma. Se pide como lo haría un
    //    coordinador, con la clave del miembro 2, que firmó la versión A.
    {
        let h = PorRpc(&n.rpc);
        let publicada = |k: u64| {
            let url = s.url.clone();
            async move {
                let l = get(&format!("{url}/lote/{k}")).await;
                codigo::publicacion_de_bytes(&hex::decode(l["hex"].as_str().unwrap()).unwrap())
                    .unwrap()
            }
        };
        let p0 = publicada(0).await;
        let p1 = publicada(1).await;
        let mut b1 = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
        b1.reaplicar(&p0, &h).unwrap();
        let t1 = Cartera::tasa_minima(&n.rpc).await.unwrap();
        let pide = |prop: &quantic_l2_federada::puente::Propuesta| PideFirma {
            lote: 1,
            tasa: t1,
            txs: prop.lote.txs.iter().map(hx).collect(),
            barrer: prop
                .barridos
                .iter()
                .map(quantic_l2_servicio::miembro::DepositoJson::de)
                .collect(),
            tx: hex::encode(prop.gasto.tx.to_bytes()),
        };
        let misma = b1
            .proponer(p1.lote.txs.clone(), &p1.barridos, &h, t1)
            .unwrap();
        let mut barrer = p1.barridos.clone();
        barrer.push(quantic_l2_federada::puente::Deposito {
            origen: tercero,
            valor: 5 * QTIC,
            cuenta: id(204),
        });
        let otra_raiz = b1.proponer(p1.lote.txs.clone(), &barrer, &h, t1).unwrap();
        let mut otro_puente = pide(&misma);
        let mut tx = misma.gasto.tx.clone();
        tx.outputs.last_mut().unwrap().commitment = Hash48([0x5a; 48]);
        otro_puente.tx = hex::encode(tx.to_bytes());
        let retiro = Firmada::firmar(
            Tx::Retiro {
                de: id(201),
                destino: Hash48([0x33; 48]),
                monto: QTIC / 2,
                tarifa: 100_000,
                nonce: 0,
            },
            &llave(201),
            &fed,
        )
        .unwrap();
        let mut txs = p1.lote.txs.clone();
        txs.push(retiro);
        let otro_retiro = match b1.proponer(txs.clone(), &p1.barridos, &h, t1) {
            Ok(prop) => pide(&prop),
            // Si el retiro no vale sobre ese estado, se pide igual: tampoco se firma.
            Err(e) => {
                eprintln!("el retiro no vale sobre el estado del lote 0: {e}");
                PideFirma {
                    txs: txs.iter().map(hx).collect(),
                    ..pide(&misma)
                }
            }
        };
        let url2 = ms[2].as_ref().unwrap().url.clone();
        for (que, pf) in [
            ("otra raíz", pide(&otra_raiz)),
            ("otra salida puente", otro_puente),
            ("otro retiro", otro_retiro),
        ] {
            let antes = firmados(&dir.0, 2);
            let b = serde_json::to_vec(&pf).unwrap();
            let (st, v) = pedir(&url2, 2, "/firmar", &b, ahora()).await;
            assert_ne!(st, StatusCode::OK, "{que}: {v}");
            assert_eq!(firmados(&dir.0, 2), antes, "{que}: no anota nada");
        }
    }
    ms[0] = None;
    ms[1] = None;
    ms[0] = Some(
        miembro_con(
            &dir.0,
            0,
            n.rpc_port,
            &inicial,
            &[("QUANTIC_L2_PRUEBA_PARAR", "firmado-otra-vez")],
        )
        .await,
    );
    ms[1] = Some(
        miembro_con(
            &dir.0,
            1,
            n.rpc_port,
            &inicial,
            &[("QUANTIC_L2_PRUEBA_PARAR", "sigo-otra-version")],
        )
        .await,
    );
    let urls = urls_de(&ms, &caido);
    drop(s);
    s = coordinador_con(
        &dir.0,
        n.rpc_port,
        &inicial,
        &urls,
        &[("QUANTIC_L2_PRUEBA_PARAR", "reemplazado")],
    )
    .await;
    armar_en_segundo_plano(&s.url);
    esperar_log(&s.log, "parado en reemplazado", 180).await;
    esperar_log(
        &ms[0].as_ref().unwrap().log,
        "parado en firmado-otra-vez",
        10,
    )
    .await;
    let tx_b = txid_del_lote_en_disco(&dir.0.join("datos/lotes/00000001.bin"));
    assert_ne!(tx_b, tx_a);
    ms[0] = None;
    drop(s);
    ms[0] = Some(miembro(&dir.0, 0, n.rpc_port, &inicial).await);
    let urls = urls_de(&ms, &caido);
    s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    // Al arrancar, el coordinador manda la versión B y avisa a los miembros.
    let fin = Instant::now() + Duration::from_secs(60);
    while !en_mempool(n, &tx_b).await {
        assert!(
            Instant::now() < fin,
            "la versión B no llegó a la mempool de n0"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    esperar_log(
        &ms[1].as_ref().unwrap().log,
        "parado en sigo-otra-version",
        60,
    )
    .await;
    ms[1] = None;
    ms[1] = Some(miembro(&dir.0, 1, n.rpc_port, &inicial).await);
    let urls = urls_de(&ms, &caido);
    drop(s);
    s = coordinador(&dir.0, n.rpc_port, &inicial, &urls).await;
    let e = get(&format!("{}/estado", s.url)).await;
    assert_eq!(e["versiones"]["lote"], 1, "{e}");
    assert_eq!(e["versiones"]["publicadas"], 2, "{e}");
    let _ = tasa;
    red.minar(0, 1, &minero, &[0, 1]).await;
    for (i, m) in ms.iter().enumerate() {
        let u = &m.as_ref().unwrap().url;
        let fin = Instant::now() + Duration::from_secs(60);
        while txid_del_lote(u, 1).await != tx_b {
            assert!(Instant::now() < fin, "miembro {i} no sigue la versión B");
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    // 8. En la otra mitad (n2 y n3) se confirma la versión A, en una rama más larga. Al unir,
    //    la red se queda con A: el coordinador y los miembros la siguen.
    let ganadora = red.minar(2, 3, &minero, &[2, 3]).await;
    assert!(
        PorRpc(&red.nodos[2].rpc)
            .confirmaciones(&h48(&tx_a))
            .is_some()
    );
    red.unir().await;
    red.esperar_punta(&todos, &ganadora).await;
    esperar_log(&s.log, "se confirmó otra versión", 60).await;
    assert_eq!(txid_del_lote(&s.url, 1).await, tx_a);
    let e = get(&format!("{}/estado", s.url)).await;
    for (i, m) in ms.iter().enumerate() {
        let u = &m.as_ref().unwrap().url;
        let fin = Instant::now() + Duration::from_secs(60);
        while txid_del_lote(u, 1).await != tx_a {
            assert!(Instant::now() < fin, "miembro {i} no sigue la versión A");
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        assert_eq!(
            get(&format!("{u}/estado")).await["raiz_estado"],
            e["raiz_estado"],
            "miembro {i}"
        );
    }
    // Lo que reconstruye cualquiera desde lo publicado coincide.
    let h = PorRpc(&n.rpc);
    let mut v = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
    for k in 0..=1 {
        let l = get(&format!("{}/lote/{k}", s.url)).await;
        let b = hex::decode(l["hex"].as_str().unwrap()).unwrap();
        v.reaplicar(&codigo::publicacion_de_bytes(&b).unwrap(), &h)
            .unwrap();
    }
    assert_eq!(e["raiz_estado"], json!(hex::encode(v.estado().raiz().0)));
    assert!(
        u128::from(v.vigente().1) >= v.deuda(),
        "el puente cubre la deuda"
    );

    // 9. Con A firme, sigue el lote 2 (acredita el primer depósito).
    red.minar(0, 21, &minero, &todos).await;
    let (st, r) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_eq!(
        (st, r["lote"].clone()),
        (StatusCode::OK, json!(2)),
        "{r}\n{}",
        std::fs::read_to_string(&s.log).unwrap_or_default()
    );
}

fn h48(t: &str) -> Hash48 {
    Hash48(hex::decode(t).unwrap().try_into().unwrap())
}

fn txid_del_lote_en_disco(ruta: &Path) -> String {
    let b = std::fs::read(ruta).unwrap();
    hex::encode(ids::txid(&codigo::publicacion_de_bytes(&b).unwrap().tx).0)
}

/// La tasa de cada nodo, por su RPC.
async fn tasas(red: &Red) -> Vec<u64> {
    let mut v = Vec::new();
    for n in &red.nodos {
        v.push(Cartera::tasa_minima(&n.rpc).await.unwrap());
    }
    v
}

/// § 12 de `docs/l2/federada.md`: la tasa de un lote cuando los nodos no coinciden. Los
/// miembros 0 a 7 miran a n0 (el del coordinador) y los 8 a 14, a n1. La L2 sigue cuando se
/// reinicia el nodo del coordinador tras una subida de tasa, cuando se reinicia el nodo de los
/// miembros y cuando 4 miembros mienten con mínimas enormes. Si responden menos de `k`, no se
/// propone nada. Y si alguien pide más que el máximo permitido, ningún miembro firma.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tasa_entre_nodos_distintos() {
    let dir = Carpeta::new("tasa-nodos");
    let extra = format!("{}mempool_mb = 1\n", extra_rpc());
    let q = quanticd();
    let qs = q.to_str().unwrap();
    let mut red = Red::arrancar(qs, "l2-tasa-nodos", &extra).await;
    let todos = [0, 1, 2, 3];
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let minero = c.texto(&c.direcciones()[0]).unwrap();
    let mut cartera = c;
    // Monedas para tres subidas de tasa, todas a 40 (la mínima queda en ~41, por debajo del
    // tope de 64).
    let mut f = Firmante::new(Cuenta::quantic());
    let mut monedas = f.fondear(&red, 700).await;
    red.minar(0, 110, &minero, &todos).await;
    let mut tandas = Vec::new();
    for _ in 0..3 {
        tandas.push(
            f.preparar(&red.nodos[0], &plan_fijo(220, 1, 1, 40), &mut monedas)
                .await,
        );
    }
    let p = params();
    let (rpc0, rpc1) = (red.nodos[0].rpc_port, red.nodos[1].rpc_port);
    // Paga desde n0 y confirma con un bloque.
    async fn pagar(
        red: &Red,
        cartera: &mut Cartera,
        compromiso: Hash48,
        monto: u64,
        minero: &str,
    ) -> OutPoint {
        let n = &red.nodos[0];
        let a = address::encode(ChainParams::regtest().hrp, &compromiso).unwrap();
        let envio = cartera
            .preparar_envio(&n.rpc, &a, monto, None)
            .await
            .unwrap();
        cartera::enviar(&n.rpc, &envio).await.unwrap();
        let vout = envio
            .tx
            .outputs
            .iter()
            .position(|o| o.commitment == compromiso && o.value.0 == monto)
            .unwrap();
        red.minar(0, 1, minero, &[0, 1, 2, 3]).await;
        OutPoint {
            txid: ids::txid(&envio.tx),
            vout: u32::try_from(vout).unwrap(),
        }
    }
    let inicial = pagar(&red, &mut cartera, p.compromiso_puente(), QTIC, &minero).await;
    let rpc_de = |i: usize| if i < 8 { rpc0 } else { rpc1 };
    let caido = format!("http://127.0.0.1:{}", puerto_libre());
    let mut ms: Vec<Option<Atiende>> = Vec::new();
    for i in 0..15 {
        ms.push(Some(miembro(&dir.0, i, rpc_de(i), &inicial).await));
    }
    let mut s = coordinador(&dir.0, rpc0, &inicial, &urls_de(&ms, &caido)).await;
    // Un lote que barre un depósito nuevo (cuenta 210 + j): lo arma y lo confirma.
    let mut j = 0u8;
    let mut un_lote = async |red: &Red, cartera: &mut Cartera, s: &Atiende, que: &str| -> u64 {
        let o = pagar(
            red,
            cartera,
            p.compromiso_deposito(&id(210 + j)),
            5 * QTIC,
            &minero,
        )
        .await;
        let d = json!({ "origen": inicial_txt(&o), "cuenta": hex::encode(id(210 + j).0) });
        j += 1;
        let (st, v) = post(&format!("{}/deposito", s.url), d.to_string()).await;
        assert_eq!(
            st,
            StatusCode::OK,
            "{que}: {v}\n{}",
            std::fs::read_to_string(&s.log).unwrap_or_default()
        );
        let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
        assert_eq!(
            st,
            StatusCode::OK,
            "{que}: {v}\n{}",
            std::fs::read_to_string(&s.log).unwrap_or_default()
        );
        let n = v["lote"].as_u64().unwrap_or_else(|| panic!("{que}: {v}"));
        red.minar(0, 1, &minero, &[0, 1, 2, 3]).await;
        n
    };
    assert_eq!(un_lote(&red, &mut cartera, &s, "lote inicial").await, 0);

    // 1. Cuatro miembros (dos de cada nodo) mienten con una mínima enorme: la k-ésima más baja
    //    es la de un honesto y el lote sale a la tasa de siempre.
    let mentirosos = [0usize, 1, 8, 9];
    for &i in &mentirosos {
        ms[i] = None;
        ms[i] = Some(
            miembro_con(
                &dir.0,
                i,
                rpc_de(i),
                &inicial,
                &[("QUANTIC_L2_PRUEBA_TASA", "1000000000")],
            )
            .await,
        );
    }
    // Los miembros vuelven en otros puertos: el coordinador arranca con sus direcciones nuevas.
    drop(s);
    s = coordinador(&dir.0, rpc0, &inicial, &urls_de(&ms, &caido)).await;
    let reposo = tasas(&red).await;
    assert!(reposo.iter().all(|t| *t == reposo[0]), "{reposo:?}");
    assert_eq!(un_lote(&red, &mut cartera, &s, "4 mentirosos").await, 1);
    // Respondieron los 15, y la tasa es la de los honestos.
    esperar_log(
        &s.log,
        &format!(
            "tasa del lote: {} (la de mi nodo, {}; 15 miembros",
            reposo[0], reposo[0]
        ),
        10,
    )
    .await;
    for &i in &mentirosos {
        ms[i] = None;
        ms[i] = Some(miembro(&dir.0, i, rpc_de(i), &inicial).await);
    }
    drop(s);
    s = coordinador(&dir.0, rpc0, &inicial, &urls_de(&ms, &caido)).await;

    // 2. Con 5 miembros caídos responden 10 de los 11 que hacen falta: no se propone nada, y lo
    //    dice. Al volver, sigue.
    for m in &mut ms[10..] {
        *m = None;
    }
    let (st, v) = post(&format!("{}/armar", s.url), String::new()).await;
    assert_ne!(st, StatusCode::OK, "{v}");
    esperar_log(&s.log, "no se propone ningún lote", 30).await;
    assert!(!dir.0.join("datos/propuesta.json").exists());
    for (i, m) in ms.iter_mut().enumerate().skip(10) {
        *m = Some(miembro(&dir.0, i, rpc_de(i), &inicial).await);
    }
    drop(s);
    s = coordinador(&dir.0, rpc0, &inicial, &urls_de(&ms, &caido)).await;

    // 3. Sube la tasa en toda la red y se reinicia el nodo del coordinador: n0 vuelve con la
    //    mínima de siempre y n1 sigue alto. Antes, los miembros de n1 rechazaban la tasa de n0.
    let reposo = reposo[1];
    subir_tasa(&red, 0, &todos, &tandas[0], &minero).await;
    // Si las transacciones no llenaron también la mempool de n1, se la llena aparte.
    if tasas(&red).await[1] <= 2 * reposo {
        subir_tasa(&red, 1, &todos, &tandas[1], &minero).await;
    }
    red.reiniciar(0, qs, &extra).await;
    let t = tasas(&red).await;
    assert!(t[1] > 2 * t[0], "los nodos tienen que no coincidir: {t:?}");
    assert_eq!(
        un_lote(&red, &mut cartera, &s, "nodo del coordinador reiniciado").await,
        2
    );

    // 4. Sube otra vez en n0 (n1 sigue alto) y se reinicia el nodo de los miembros 8 a 14.
    subir_tasa(&red, 0, &todos, &tandas[2], &minero).await;
    red.reiniciar(1, qs, &extra).await;
    let t = tasas(&red).await;
    assert!(t[0] > 2 * t[1], "los nodos tienen que no coincidir: {t:?}");
    assert_eq!(
        un_lote(&red, &mut cartera, &s, "nodo de miembros reiniciado").await,
        3
    );

    // 5. Un coordinador que pide más que el máximo permitido (`max(2·mínima, 64)` en cada
    //    nodo): nadie firma, y nadie anota nada.
    let pide_tasa = 10_000;
    for t in tasas(&red).await {
        assert!(pide_tasa > tasa_maxima(t, TASA_TOPE_POR_DEFECTO), "{t}");
    }
    let pide = PideFirma {
        lote: 4,
        tasa: pide_tasa,
        txs: vec![],
        barrer: vec![],
        tx: String::new(),
    };
    let cuerpo = serde_json::to_vec(&pide).unwrap();
    for (i, m) in ms.iter().enumerate() {
        let antes = firmados(&dir.0, i);
        let (st, v) = pedir(&m.as_ref().unwrap().url, i, "/firmar", &cuerpo, ahora()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "miembro {i}: {v}");
        assert!(
            v.to_string().contains("fuera de lo aceptado"),
            "miembro {i}: {v}"
        );
        assert_eq!(firmados(&dir.0, i), antes, "miembro {i}");
    }
}

/// Tarifa y altura de cada versión del lote `n` que anotó el miembro `i` (líneas `w`).
fn firmas_w(dir: &Path, i: usize, n: u64) -> Vec<(u64, u64)> {
    firmados(dir, i)
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split(' ').collect();
            (c.len() == 7 && c[0] == "w" && c[1] == n.to_string())
                .then(|| (c[4].parse().unwrap(), c[5].parse().unwrap()))
        })
        .collect()
}

/// Límite de gasto de cada miembro (`docs/l2/federada.md` § 13), con una ventana de 20 bloques
/// y un límite que da para dos lotes:
/// - un coordinador que encadena lotes no consigue firma para el tercero, ni pidiéndolo a la
///   tasa más alta, ni con un lote vacío; la transacción queda pendiente y no se pierde;
/// - reiniciar a los miembros no libera nada (las alturas están en `firmados.reg`), ni una
///   reorganización que saca de la cadena el último lote;
/// - cuando los dos primeros salen de la ventana, el tercero se firma;
/// - un reemplazo por tarifa cuenta una sola vez, con su tarifa mayor.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn limite_de_gasto_del_coordinador() {
    const VENTANA: u64 = 20;
    let dir = Carpeta::new("limite-gasto");
    let q = quanticd();
    let red = Red::arrancar(q.to_str().unwrap(), "l2-limite", &extra_rpc()).await;
    let todos = [0, 1, 2, 3];
    let n = &red.nodos[0];
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let minero = c.texto(&c.direcciones()[0]).unwrap();
    let mut cartera = c;
    red.minar(0, 110, &minero, &todos).await;
    let p = params();
    let fed = p.id();
    let mut pagar = async |compromiso: Hash48, monto: u64| {
        let a = address::encode(ChainParams::regtest().hrp, &compromiso).unwrap();
        let envio = cartera
            .preparar_envio(&n.rpc, &a, monto, None)
            .await
            .unwrap();
        cartera::enviar(&n.rpc, &envio).await.unwrap();
        let vout = envio
            .tx
            .outputs
            .iter()
            .position(|o| o.commitment == compromiso && o.value.0 == monto)
            .unwrap();
        OutPoint {
            txid: ids::txid(&envio.tx),
            vout: u32::try_from(vout).unwrap(),
        }
    };
    let inicial = pagar(p.compromiso_puente(), QTIC).await;
    red.minar(0, 1, &minero, &todos).await;
    let origen = pagar(p.compromiso_deposito(&id(201)), 3 * QTIC).await;
    red.minar(0, 1, &minero, &todos).await;

    let caido = format!("http://127.0.0.1:{}", puerto_libre());
    let cfg = |limite: u64| format!("limite_tarifas = {limite}\nventana_gasto = {VENTANA}\n");
    let arrancar = async |limite: u64| {
        let mut ms: Vec<Option<Atiende>> = Vec::new();
        for i in 0..15 {
            ms.push(Some(
                miembro_extra(&dir.0, i, n.rpc_port, &inicial, &[], &cfg(limite)).await,
            ));
        }
        ms
    };
    let mut ms = arrancar(LIMITE_TARIFAS_POR_DEFECTO).await;
    let mut s = coordinador(&dir.0, n.rpc_port, &inicial, &urls_de(&ms, &caido)).await;
    let armar = async |s: &Atiende| post(&format!("{}/armar", s.url), String::new()).await;

    // Lote 0 (barre el depósito), lote 1 (lo acredita, con `c_dep` confirmaciones) y lote 2 (una
    // transferencia).
    let d = json!({ "origen": inicial_txt(&origen), "cuenta": hex::encode(id(201).0) });
    let (st, v) = post(&format!("{}/deposito", s.url), d.to_string()).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (st, v) = armar(&s).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(0)), "{v}");
    red.minar(0, 30, &minero, &todos).await;
    let (st, v) = armar(&s).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(1)), "{v}");
    red.minar(0, 1, &minero, &todos).await;
    let (st, v) = post(
        &format!("{}/tx", s.url),
        hx(&pago(201, 203, QTIC / 10, 0, &fed)),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    // La red se parte antes del lote 2: solo n0 y n1 lo ven, y la reorganización del paso 4 lo
    // saca de la cadena.
    red.partir().await;
    let (st, v) = armar(&s).await;
    assert_eq!((st, v["lote"].clone()), (StatusCode::OK, json!(2)), "{v}");
    for m in &ms {
        al_dia(&m.as_ref().unwrap().url, 2).await;
    }
    let (f1, h1) = firmas_w(&dir.0, 0, 2)[0];
    // Un lote por bloque (`lotes_por_bloque` = 1 por defecto): sin un bloque nuevo, el
    // coordinador no arma otro, ni pide firmas; la transferencia queda pendiente.
    let t2 = pago(201, 204, QTIC / 10, 1, &fed);
    let (st, v) = post(&format!("{}/tx", s.url), hx(&t2)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let antes = firmados(&dir.0, 0);
    let (st, v) = armar(&s).await;
    assert_eq!(
        (st, v["lote"].clone()),
        (StatusCode::OK, Value::Null),
        "{v}"
    );
    assert_eq!(get(&format!("{}/estado", s.url)).await["pendientes"], 1);
    assert_eq!(firmados(&dir.0, 0), antes);
    // Lo de antes que sigue dentro de la ventana (el lote 0 ya salió: se minaron 30 bloques).
    let f0: u64 = (0..2)
        .map(|k| firmas_w(&dir.0, 0, k)[0])
        .filter(|(_, a)| a + VENTANA > h1)
        .map(|(f, _)| f)
        .sum();
    assert!(f0 > 0 && f1 > 0, "{f0} {f1}");

    // 1. Los miembros se reinician con un límite que da para lo que está en la ventana y medio
    //    lote más.
    let limite = f0 + f1 + f1 / 2;
    drop(s);
    ms.clear();
    ms = arrancar(limite).await;
    s = coordinador(&dir.0, n.rpc_port, &inicial, &urls_de(&ms, &caido)).await;

    // 2. Un coordinador malicioso (la prueba, con la clave de cada miembro) pide el lote 3 a la
    //    tasa más alta que aceptan, o vacío: nadie firma ni anota nada.
    let h = PorRpc(&n.rpc);
    let sobre = |hasta: u64| {
        let mut b = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
        for k in 0..hasta {
            let l = std::fs::read(dir.0.join(format!("datos/lotes/{k:08}.bin"))).unwrap();
            b.reaplicar(&codigo::publicacion_de_bytes(&l).unwrap(), &h)
                .unwrap();
        }
        b
    };
    let minima = Cartera::tasa_minima(&n.rpc).await.unwrap();
    let pide = |lote: u64, tasa: u64, prop: &quantic_l2_federada::puente::Propuesta| PideFirma {
        lote,
        tasa,
        txs: prop.lote.txs.iter().map(hx).collect(),
        barrer: prop
            .barridos
            .iter()
            .map(quantic_l2_servicio::miembro::DepositoJson::de)
            .collect(),
        tx: hex::encode(prop.gasto.tx.to_bytes()),
    };
    let alta = tasa_maxima(minima, TASA_TOPE_POR_DEFECTO);
    let cara = sobre(3).proponer(vec![t2.clone()], &[], &h, alta).unwrap();
    let vacia = sobre(3).proponer(vec![], &[], &h, minima).unwrap();
    for (que, pf, limite_gasto) in [
        ("a la tasa más alta", pide(3, alta, &cara), true),
        ("vacío", pide(3, minima, &vacia), false),
    ] {
        let b = serde_json::to_vec(&pf).unwrap();
        for (i, m) in ms.iter().enumerate() {
            let antes = firmados(&dir.0, i);
            let (st, v) = pedir(&m.as_ref().unwrap().url, i, "/firmar", &b, ahora()).await;
            assert_ne!(st, StatusCode::OK, "{que}, miembro {i}: {v}");
            assert_eq!(
                v["limite_gasto"] == true,
                limite_gasto,
                "{que}, miembro {i}: {v}"
            );
            assert_eq!(
                firmados(&dir.0, i),
                antes,
                "{que}, miembro {i}: no anota nada"
            );
        }
    }

    // 3. El coordinador de verdad (reiniciado en el paso 1, así que puede armar uno en esta
    //    punta), con la transferencia pendiente: no consigue firmas, lo avisa y la
    //    transferencia sigue pendiente.
    let (st, v) = armar(&s).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert!(
        lineas(&s.log, "límite de gasto") >= 11,
        "{}",
        std::fs::read_to_string(&s.log).unwrap()
    );
    assert_eq!(get(&format!("{}/estado", s.url)).await["pendientes"], 1);

    // 4. Reorganización: n0 y n1 confirman el lote 2 en 2 bloques, n2 y n3 minan 4 sin él, y al
    //    unir la red gana la cadena sin el lote 2. Nada se libera.
    red.minar(0, 2, &minero, &[0, 1]).await;
    red.minar(2, 4, &minero, &[2, 3]).await;
    red.unir().await;
    let punta = red.nodos[2].punta().await;
    red.esperar_punta(&todos, &punta).await;
    let info = n.rpc.call("getblockchaininfo", vec![]).await.unwrap();
    let ahora_h = info["blocks"].as_u64().unwrap();
    assert!(ahora_h < h1 + VENTANA, "{ahora_h} {h1}");
    let (st, v) = armar(&s).await;
    assert_eq!(st, StatusCode::BAD_GATEWAY, "{v}");
    assert_eq!(get(&format!("{}/estado", s.url)).await["pendientes"], 1);

    // 5. Cuando los lotes 0 a 2 salen de la ventana, el 3 se firma: no se perdió nada.
    red.minar(0, h1 + VENTANA - ahora_h, &minero, &todos).await;
    let (st, v) = armar(&s).await;
    assert_eq!(
        (st, v["lote"].clone()),
        (StatusCode::OK, json!(3)),
        "{v}\n{}",
        std::fs::read_to_string(&s.log).unwrap_or_default()
    );
    assert_eq!(get(&format!("{}/estado", s.url)).await["pendientes"], 0);
    for m in &ms {
        al_dia(&m.as_ref().unwrap().url, 3).await;
    }
    let (f2, _) = firmas_w(&dir.0, 0, 3)[0];

    // 6. Reemplazo por tarifa del lote 3, con un límite de dos veces y media su tarifa: una
    //    versión al doble de tasa se firma (cuenta una vez, con la tarifa mayor; si contara las
    //    dos, pasaría del límite). Otra al triple, no.
    drop(s);
    ms.clear();
    ms = arrancar(f2 * 5 / 2).await;
    let p2 = codigo::publicacion_de_bytes(
        &std::fs::read(dir.0.join("datos/lotes/00000003.bin")).unwrap(),
    )
    .unwrap();
    let tasa2 = minima;
    let mut firmaron = 0;
    let doble = sobre(3)
        .proponer(p2.lote.txs.clone(), &p2.barridos, &h, 2 * tasa2)
        .unwrap();
    let b = serde_json::to_vec(&pide(3, 2 * tasa2, &doble)).unwrap();
    for (i, m) in ms.iter().enumerate() {
        let (st, v) = pedir(&m.as_ref().unwrap().url, i, "/firmar", &b, ahora()).await;
        if st == StatusCode::OK {
            firmaron += 1;
        } else {
            eprintln!("miembro {i}: {st} {v}");
        }
    }
    assert_eq!(firmaron, 15);
    let versiones = firmas_w(&dir.0, 0, 3);
    assert_eq!(versiones.len(), 2, "{versiones:?}");
    assert!(
        versiones[1].0 <= f2 * 5 / 2 && versiones[1].0 + f2 > f2 * 5 / 2,
        "{versiones:?}"
    );
    let triple = sobre(3)
        .proponer(p2.lote.txs.clone(), &p2.barridos, &h, 3 * tasa2)
        .unwrap();
    let b = serde_json::to_vec(&pide(3, 3 * tasa2, &triple)).unwrap();
    for (i, m) in ms.iter().enumerate() {
        let antes = firmados(&dir.0, i);
        let (st, v) = pedir(&m.as_ref().unwrap().url, i, "/firmar", &b, ahora()).await;
        assert_eq!(
            (st, v["limite_gasto"].clone()),
            (StatusCode::CONFLICT, json!(true)),
            "miembro {i}: {v}"
        );
        assert_eq!(firmados(&dir.0, i), antes, "miembro {i}");
    }
}
