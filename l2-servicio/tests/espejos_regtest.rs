//! Dos espejos (`quantic-l2-espejo`) contra un `quanticd` regtest efímero. Solo 127.0.0.1,
//! carpetas temporales, todo se apaga al terminar. Llaves y datos PRUEBA-NO-USAR.
//!
//! - Cada espejo copia los lotes y los verifica con su propio usuario RPC; no copia uno cuya
//!   transacción aún no está en un bloque.
//! - Una fuente que miente (un lote con un byte cambiado, el lote de otro número, otro lote
//!   firmado con el mismo número que no está en la cadena) se detecta, y el espejo copia el
//!   bueno de otra fuente.
//! - Con el servicio apagado, el estado se reconstruye solo desde un espejo: con el puente de
//!   `l2-federada` y arrancando un servicio nuevo con esos lotes.
//!
//! Necesita `quanticd` ya compilado. Solo Unix: los secretos se leen de archivos 0600.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    collections::HashMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use quantic_cli::cartera::{self, Cartera};
use quantic_consensus::ChainParams;
use quantic_crypto::{hybrid, ids};
use quantic_l2_federada::{
    codigo,
    puente::{Parametros, Puente},
    tx::{Firmada, Tx, id_de},
};
use quantic_l2_servicio::{METODOS, PorRpc, llave_de_prueba};
use quantic_primitives::{Hash48, OutPoint};
use quantic_testkit::red::{INTENTOS_PUERTO, Nodo, dice_puerto_ocupado, puerto_libre};
use quantic_wallet::address;
use reqwest::StatusCode;
use serde_json::{Value, json};

const FRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                     zoo zoo zoo zoo vote";
const CLAVE: &str = "PRUEBA-NO-USAR-clave-de-los-espejos-l2";
const QTIC: u64 = 100_000_000;
const T_R: u32 = 40;
const T_D: u32 = 60;

fn llave(n: u8) -> hybrid::SecretKey {
    llave_de_prueba(&[n; 32]).unwrap()
}

fn id(n: u8) -> Hash48 {
    id_de(&llave(n).public())
}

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
        let d = std::env::temp_dir().join(format!("espejos-l2-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let privado = |n: &str, t: &str| {
            let p = d.join(n);
            std::fs::write(&p, t).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
        };
        privado("clave-rpc", CLAVE);
        let semillas: String = (1..=11u8)
            .map(|n| format!("{}\n", hex::encode([n; 32])))
            .collect();
        privado("firmantes", &semillas);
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

fn txt(o: &OutPoint) -> String {
    format!("{}:{}", hex::encode(o.txid.0), o.vout)
}

struct Atiende {
    _p: Proceso,
    url: String,
    log: PathBuf,
}

fn cliente() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap()
}

async fn lanzar(bin: &str, dir: &Path, nombre: &str, cfg: impl Fn(u16) -> String) -> Atiende {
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
        let mut hijo = Command::new(bin)
            .arg("--config")
            .arg(&ruta)
            .stdout(salida.try_clone().unwrap())
            .stderr(salida)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let url = format!("http://127.0.0.1:{puerto}");
        let fin = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(Some(_)) = hijo.try_wait() {
                let t = std::fs::read_to_string(&log).unwrap_or_default();
                if dice_puerto_ocupado(&t) {
                    break;
                }
                panic!("{nombre} terminó: {t}");
            }
            if http.get(format!("{url}/estado")).send().await.is_ok() {
                return Atiende {
                    _p: Proceso(hijo),
                    url,
                    log,
                };
            }
            assert!(Instant::now() < fin, "{nombre} no respondió");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    panic!("sin puerto libre para {nombre}");
}

async fn servicio(dir: &Path, datos: &str, rpc: u16, inicial: &OutPoint) -> Atiende {
    let d = dir.display();
    let (ini, comun) = (txt(inicial), comun(dir));
    lanzar(
        env!("CARGO_BIN_EXE_quantic-l2-servicio"),
        dir,
        &format!("servicio-{datos}"),
        |p| {
            format!(
                "[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{p}'\n\
                 rpc = 'http://127.0.0.1:{rpc}'\nrpc_usuario = 'l2'\n\
                 rpc_contrasena_archivo = '{d}/clave-rpc'\n[l2]\ndatos = '{d}/{datos}'\n\
                 firmantes_archivo = '{d}/firmantes'\n{comun}puente_inicial = '{ini}'\n"
            )
        },
    )
    .await
}

async fn espejo(
    dir: &Path,
    nombre: &str,
    rpc: u16,
    inicial: &OutPoint,
    fuentes: &[&str],
) -> Atiende {
    let d = dir.display();
    let (ini, comun) = (txt(inicial), comun(dir));
    let f = fuentes
        .iter()
        .map(|u| format!("'{u}'"))
        .collect::<Vec<_>>()
        .join(", ");
    lanzar(env!("CARGO_BIN_EXE_quantic-l2-espejo"), dir, nombre, |p| {
        format!(
            "[servidor]\nred = 'regtest'\nescuchar = '127.0.0.1:{p}'\n\
             rpc = 'http://127.0.0.1:{rpc}'\nrpc_usuario = '{nombre}'\n\
             rpc_contrasena_archivo = '{d}/clave-rpc'\n[espejo]\ndatos = '{d}/datos-{nombre}'\n\
             {comun}puente_inicial = '{ini}'\nfuentes = [{f}]\ncada_s = 1\n"
        )
    })
    .await
}

async fn get(url: &str) -> Value {
    let r = cliente().get(url).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK, "{url}");
    r.json().await.unwrap()
}

async fn post(url: &str, cuerpo: String) -> Value {
    let r = cliente().post(url).body(cuerpo).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::OK, "{url}");
    r.json().await.unwrap()
}

async fn hasta_lote(url: &str, n: u64) {
    let fin = Instant::now() + Duration::from_secs(30);
    while get(&format!("{url}/estado")).await["lote"] != json!(n) {
        assert!(Instant::now() < fin, "{url} no llegó al lote {n}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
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

/// Una fuente que copia al servicio, salvo los lotes que tiene reemplazados.
async fn mentirosa(
    servicio: String,
    falsos: Arc<Mutex<HashMap<u64, Vec<u8>>>>,
) -> (String, tokio::task::JoinHandle<()>) {
    use axum::{Router, extract::Path as Ruta, routing::get as rget};
    let escucha = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", escucha.local_addr().unwrap());
    let app = Router::new().route(
        "/lote/{n}",
        rget(move |Ruta(n): Ruta<u64>| {
            let (servicio, falsos) = (servicio.clone(), falsos.clone());
            async move {
                let falso = falsos.lock().unwrap().get(&n).cloned();
                // Vacío: todavía no tiene ese lote (404), ni el verdadero ni el falso.
                if falso.as_ref().is_some_and(Vec::is_empty) {
                    return (StatusCode::NOT_FOUND, String::new());
                }
                if let Some(b) = falso {
                    return (
                        StatusCode::OK,
                        json!({ "numero": n, "hex": hex::encode(b) }).to_string(),
                    );
                }
                match cliente().get(format!("{servicio}/lote/{n}")).send().await {
                    Ok(r) => (r.status(), r.text().await.unwrap_or_default()),
                    Err(_) => (StatusCode::BAD_GATEWAY, String::new()),
                }
            }
        }),
    );
    let h = tokio::spawn(async move {
        let _ = axum::serve(escucha, app).await;
    });
    (url, h)
}

/// Un paso TCP hacia el RPC del nodo que se puede cortar: cortado (`true`), cierra las
/// conexiones abiertas y responde 503 a las nuevas.
async fn paso_cortable(destino: u16) -> (u16, tokio::sync::watch::Sender<bool>) {
    use tokio::io::AsyncWriteExt;
    let escucha = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let puerto = escucha.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        while let Ok((mut c, _)) = escucha.accept().await {
            let mut rx = rx.clone();
            tokio::spawn(async move {
                if *rx.borrow() {
                    let _ = c
                        .write_all(
                            b"HTTP/1.1 503 Service Unavailable\r\ncontent-length: 0\r\n\
                              connection: close\r\n\r\n",
                        )
                        .await;
                    return;
                }
                let Ok(mut d) = tokio::net::TcpStream::connect(("127.0.0.1", destino)).await else {
                    return;
                };
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut c, &mut d) => {}
                    _ = rx.wait_for(|cortado| *cortado) => {}
                }
            });
        }
    });
    (puerto, tx)
}

fn lineas_de(log: &Path, que: &str) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .matches(que)
        .count()
}

/// Espera a que el registro de un espejo diga `que`.
async fn hasta_linea(log: &Path, que: &str) {
    let fin = Instant::now() + Duration::from_secs(30);
    while lineas_de(log, que) == 0 {
        assert!(
            Instant::now() < fin,
            "{que}: {}",
            std::fs::read_to_string(log).unwrap_or_default()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Espera a que el espejo cuente más de `antes` fallos propios y el último diga `dice`. Mientras
/// tanto puede contar otros (cada ronda que falla suma uno): se espera al que se busca.
async fn hasta_fallo_propio(url: &str, antes: u64, dice: &str) -> Value {
    let fin = Instant::now() + Duration::from_secs(30);
    loop {
        let e = get(&format!("{url}/estado")).await;
        if e["fallos_propios"].as_u64().unwrap() > antes
            && e["ultimo_fallo_propio"]
                .as_str()
                .is_some_and(|f| f.contains(dice))
        {
            return e;
        }
        assert!(
            Instant::now() < fin,
            "{url} no tuvo un fallo propio con «{dice}»: {e}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dos_espejos_verifican_detectan_a_una_fuente_que_miente_y_reconstruyen() {
    let dir = Carpeta::new("todo");
    let usuarios = ["l2", "espejo-a", "espejo-b", "espejo-c"];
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

    let s = servicio(&dir.0, "datos", n.rpc_port, &inicial).await;
    let falsos = Arc::new(Mutex::new(HashMap::new()));
    let (mentira, _h) = mentirosa(s.url.clone(), falsos.clone()).await;
    // El espejo A copia del servicio; el B, de la mentirosa (primero) y del servicio a través
    // de una puerta honrada (una fuente sin lotes reemplazados), que la prueba puede cerrar
    // para un lote: da 404, como si todavía no lo tuviera.
    let puerta_b = Arc::new(Mutex::new(HashMap::new()));
    let (honrada, _h2) = mentirosa(s.url.clone(), puerta_b.clone()).await;
    let a = espejo(&dir.0, "espejo-a", n.rpc_port, &inicial, &[&s.url]).await;
    let b = espejo(
        &dir.0,
        "espejo-b",
        n.rpc_port,
        &inicial,
        &[&mentira, &honrada],
    )
    .await;
    let lote = |u: &str, k: u64| format!("{u}/lote/{k}");

    // Lote 0: barrido de un depósito. Mientras su transacción no está en un bloque, ningún
    // espejo lo copia.
    let origen = pagar(p.compromiso_deposito(&id(201)), 3 * QTIC).await;
    n.minar(1, &minero).await;
    let dep = json!({ "origen": txt(&origen), "cuenta": hex::encode(id(201).0) });
    post(&format!("{}/deposito", s.url), dep.to_string()).await;
    assert_eq!(
        post(&format!("{}/armar", s.url), String::new()).await["lote"],
        0
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(get(&format!("{}/estado", a.url)).await["lote"], Value::Null);
    let r = cliente().get(lote(&a.url, 0)).send().await.unwrap();
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    n.minar(1, &minero).await;
    hasta_lote(&a.url, 0).await;
    hasta_lote(&b.url, 0).await;

    // Lote 1 (crédito): la mentirosa lo da sin su transacción de la L2, con la transacción
    // de la cadena base verdadera (que está en un bloque).
    // Hasta tener el falso, la mentirosa no da el lote 1: si diera el verdadero, B podría
    // bajarlo antes y verificarlo después del bloque, y no vería la mentira.
    // Tampoco la puerta de B: si B verificara el lote 1 verdadero en una ronda que pidió el
    // lote a la mentirosa antes del falso, o que verificó el falso justo antes del bloque, lo
    // copiaría sin ver que no se aplica. Con la puerta cerrada, B solo copia el lote 1 después
    // de verificar el falso con su transacción ya en un bloque.
    falsos.lock().unwrap().insert(1, Vec::new());
    puerta_b.lock().unwrap().insert(1, Vec::new());
    n.minar(29, &minero).await;
    assert_eq!(
        post(&format!("{}/armar", s.url), String::new()).await["lote"],
        1
    );
    let l1 = get(&lote(&s.url, 1)).await;
    let mut vaciado =
        codigo::publicacion_de_bytes(&hex::decode(l1["hex"].as_str().unwrap()).unwrap()).unwrap();
    assert!(!vaciado.lote.txs.is_empty());
    vaciado.lote.txs.clear();
    falsos
        .lock()
        .unwrap()
        .insert(1, codigo::publicacion_a_bytes(&vaciado));
    n.minar(1, &minero).await;
    hasta_linea(&b.log, "no se aplica").await;
    puerta_b.lock().unwrap().clear();
    hasta_lote(&a.url, 1).await;
    hasta_lote(&b.url, 1).await;

    // Lote 2: la mentirosa da otro lote 2, bien firmado por 11 miembros, que no está en la
    // cadena; y para el 3 da el lote 0.
    let h = PorRpc(&n.rpc);
    let mut propio = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
    for k in 0..2 {
        let v = get(&lote(&s.url, k)).await;
        let bytes = hex::decode(v["hex"].as_str().unwrap()).unwrap();
        propio
            .reaplicar(&codigo::publicacion_de_bytes(&bytes).unwrap(), &h)
            .unwrap();
    }
    let tasa = Cartera::tasa_minima(&n.rpc).await.unwrap();
    let otro = propio
        .proponer(vec![pago(201, 209, 2 * QTIC, 0, &fed)], &[], &h, tasa)
        .unwrap();
    let firmas: Vec<_> = (1..=11)
        .map(|k| otro.gasto.firmar(&llave(k)).unwrap())
        .collect();
    let tx = otro.gasto.completar(&firmas).unwrap();
    let otro2 = codigo::publicacion_a_bytes(&otro.publicacion(tx));
    falsos.lock().unwrap().insert(2, otro2);
    let l0 = hex::decode(get(&lote(&s.url, 0)).await["hex"].as_str().unwrap()).unwrap();
    falsos.lock().unwrap().insert(3, l0);
    let t1 = pago(201, 202, QTIC, 0, &fed);
    post(&format!("{}/tx", s.url), hx(&t1)).await;
    assert_eq!(
        post(&format!("{}/armar", s.url), String::new()).await["lote"],
        2
    );
    n.minar(1, &minero).await;
    let t2 = pago(202, 203, QTIC / 2, 0, &fed);
    post(&format!("{}/tx", s.url), hx(&t2)).await;
    assert_eq!(
        post(&format!("{}/armar", s.url), String::new()).await["lote"],
        3
    );
    n.minar(1, &minero).await;
    hasta_lote(&a.url, 3).await;
    hasta_lote(&b.url, 3).await;

    // B detectó a la mentirosa en los lotes 1, 2 y 3, y aun así tiene el estado bueno.
    let es = get(&format!("{}/estado", s.url)).await;
    let eb = get(&format!("{}/estado", b.url)).await;
    let ea = get(&format!("{}/estado", a.url)).await;
    assert_eq!(ea["raiz_estado"], es["raiz_estado"]);
    assert_eq!(eb["raiz_estado"], es["raiz_estado"]);
    let fuentes = eb["fuentes"].as_array().unwrap();
    assert_eq!(fuentes[0]["url"], json!(mentira));
    assert!(fuentes[0]["mentiras"].as_u64().unwrap() >= 3, "{eb}");
    assert_eq!(fuentes[1]["mentiras"], 0);
    assert_eq!(ea["fuentes"][0]["mentiras"], 0);
    let log = std::fs::read_to_string(&b.log).unwrap();
    for dice in [
        "no se aplica",
        "da otro lote 2 distinto del verificado",
        "pedí el lote 3 y dio el 0",
    ] {
        assert!(log.contains(dice), "{dice}: {log}");
    }
    for k in 0..4 {
        assert_eq!(get(&lote(&b.url, k)).await, get(&lote(&s.url, k)).await);
    }

    // Un fallo del nodo o del disco propios no es una mentira de la fuente. El espejo C habla
    // con su nodo a través de un paso que se puede cortar, y su fuente no da nada hasta que
    // se abre.
    let (paso, cortar) = paso_cortable(n.rpc_port).await;
    let puerta = Arc::new(Mutex::new(
        (0..4)
            .map(|k| (k, Vec::new()))
            .collect::<HashMap<u64, Vec<u8>>>(),
    ));
    let (fuente_c, _h3) = mentirosa(s.url.clone(), puerta.clone()).await;
    let c = espejo(&dir.0, "espejo-c", paso, &inicial, &[&fuente_c]).await;
    assert_eq!(get(&format!("{}/estado", c.url)).await["lote"], Value::Null);
    // Nodo propio caído: no copia, no acusa y lo cuenta.
    cortar.send(true).unwrap();
    puerta.lock().unwrap().clear();
    let e = hasta_fallo_propio(&c.url, 0, "mi nodo falló").await;
    assert_eq!(e["lote"], Value::Null, "{e}");
    assert_eq!(e["fuentes"][0]["mentiras"], 0, "{e}");
    assert!(
        e["ultimo_fallo_propio"]
            .as_str()
            .unwrap()
            .contains("mi nodo falló"),
        "{e}"
    );
    // Disco propio sin permiso de escritura (salvo como root, que escribe igual): tampoco.
    let lotes_c = dir.0.join("datos-espejo-c/lotes");
    std::fs::set_permissions(&lotes_c, std::fs::Permissions::from_mode(0o500)).unwrap();
    let solo_lectura = std::fs::write(lotes_c.join("prueba"), b"x").is_err();
    let antes = e["fallos_propios"].as_u64().unwrap();
    cortar.send(false).unwrap();
    if solo_lectura {
        // Antes de abrir el paso pudo sumarse otro «mi nodo falló»: se espera al del disco.
        let e = hasta_fallo_propio(&c.url, antes, "mi disco").await;
        assert_eq!(e["lote"], Value::Null, "{e}");
        assert_eq!(e["fuentes"][0]["mentiras"], 0, "{e}");
        assert!(
            e["ultimo_fallo_propio"]
                .as_str()
                .unwrap()
                .contains("mi disco"),
            "{e}"
        );
    }
    std::fs::set_permissions(&lotes_c, std::fs::Permissions::from_mode(0o700)).unwrap();
    // Con el nodo y el disco de vuelta, copia todo, y la fuente nunca mintió.
    hasta_lote(&c.url, 3).await;
    let ec = get(&format!("{}/estado", c.url)).await;
    assert_eq!(ec["raiz_estado"], es["raiz_estado"]);
    assert_eq!(ec["fuentes"][0]["mentiras"], 0, "{ec}");
    assert_eq!(lineas_de(&c.log, "miente"), 0);
    drop(c);

    // Servicio apagado: el estado se reconstruye solo desde el espejo A.
    let raiz = es["raiz_estado"].clone();
    drop(s);
    let mut desde_espejo =
        Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
    let nuevo = dir.0.join("datos-nuevo/lotes");
    std::fs::create_dir_all(&nuevo).unwrap();
    for k in 0..4u64 {
        let bytes = hex::decode(get(&lote(&a.url, k)).await["hex"].as_str().unwrap()).unwrap();
        desde_espejo
            .reaplicar(&codigo::publicacion_de_bytes(&bytes).unwrap(), &h)
            .unwrap();
        std::fs::write(nuevo.join(format!("{k:08}.bin")), &bytes).unwrap();
    }
    assert_eq!(json!(hex::encode(desde_espejo.estado().raiz().0)), raiz);
    // Y un servicio nuevo, con solo esos lotes, arranca con el mismo estado.
    let s2 = servicio(&dir.0, "datos-nuevo", n.rpc_port, &inicial).await;
    let e2 = get(&format!("{}/estado", s2.url)).await;
    assert_eq!(
        (e2["lote"].clone(), e2["raiz_estado"].clone()),
        (json!(3), raiz.clone())
    );
    let cuenta = |k: u8| format!("{}/cuenta/{}", s2.url, hex::encode(id(k).0));
    assert_eq!(get(&cuenta(203)).await["saldo"], QTIC / 2);

    // Un espejo reiniciado vuelve a cargar y verificar lo suyo.
    drop(a);
    let a = espejo(&dir.0, "espejo-a", n.rpc_port, &inicial, &[&s2.url]).await;
    let ea = get(&format!("{}/estado", a.url)).await;
    assert_eq!(
        (ea["lote"].clone(), ea["raiz_estado"].clone()),
        (json!(3), raiz)
    );

    // Lee los lotes de a uno al arrancar, con las mismas comprobaciones: con un lote dañado,
    // uno que falta o dos cambiados de lugar, no arranca.
    drop(a);
    let cfg = std::fs::read_to_string(dir.0.join("espejo-a.toml")).unwrap();
    let suyos = dir.0.join("datos-espejo-a");
    for (caso, dice) in [
        ("danado", "lote 2 mal formado"),
        ("falta", "faltan lotes"),
        ("desordenado", "no se puede volver a aplicar"),
    ] {
        let nombre = format!("espejo-{caso}");
        let datos = dir.0.join(format!("datos-{nombre}"));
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
            env!("CARGO_BIN_EXE_quantic-l2-espejo"),
            &dir.0,
            &nombre,
            &cfg.replace("datos-espejo-a'", &format!("datos-{nombre}'")),
        );
        assert!(t.contains(dice), "{caso}: {t}");
    }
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
