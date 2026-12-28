//! El servicio de la L2 de punta a punta contra un `quanticd` regtest efímero: solo 127.0.0.1,
//! carpetas temporales, todo se apaga al terminar. Llaves y datos PRUEBA-NO-USAR.
//!
//! Depósito, barrido, acreditación, transferencias, retiro, un corte a mitad de camino (con
//! transacciones pendientes y con un lote guardado que no llegó al nodo) y la reconstrucción del
//! estado desde lo publicado. Aparte, una reorganización real entre 4 nodos con transacciones
//! pendientes.
//!
//! Necesita `quanticd` ya compilado (`cargo test --workspace` lo hace; si no,
//! `cargo build -p quantic-node`). Sin él falla: no se salta. Solo Unix: los secretos se leen de
//! archivos 0600.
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
use quantic_l2_federada::{
    codigo,
    puente::{Hechos, Parametros, Puente},
    tx::{Firmada, Tx, id_de},
};
use quantic_l2_servicio::{CSP, MAX_CUERPO, METODOS, PorRpc, llave_de_prueba};
use quantic_primitives::{Hash48, OutPoint};
use quantic_testkit::red::{INTENTOS_PUERTO, Nodo, Red, dice_puerto_ocupado, puerto_libre};
use quantic_wallet::address;
use reqwest::StatusCode;
use serde_json::{Value, json};

const FRASE: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                     zoo zoo zoo zoo vote";
const CLAVE: &str = "PRUEBA-NO-USAR-clave-del-servicio-l2";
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
        let d = std::env::temp_dir().join(format!("servicio-l2-{nombre}-{}", std::process::id()));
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

/// Configuración del servicio. `extra_servidor` va en `[servidor]`.
fn config(dir: &Path, red: &str, web: u16, rpc: u16, inicial: &OutPoint, extra: &str) -> String {
    let d = dir.display();
    format!(
        "[servidor]\nred = '{red}'\nescuchar = '127.0.0.1:{web}'\nrpc = 'http://127.0.0.1:{rpc}'\n\
         rpc_usuario = 'l2'\nrpc_contrasena_archivo = '{d}/clave-rpc'\n{extra}\
         [l2]\ndatos = '{d}/datos'\nfederacion_llaves = '{d}/federacion'\n\
         firmantes_archivo = '{d}/firmantes'\nconsejo_llaves = '{d}/consejo'\n\
         k = 11\nk_consejo = 5\nt_r = {T_R}\nt_d = {T_D}\ncuenta_tarifas = '{}'\n\
         puente_inicial = '{}:{}'\n",
        hex::encode(id(250).0),
        hex::encode(inicial.txid.0),
        inicial.vout
    )
}

struct Servicio {
    _p: Proceso,
    url: String,
    http: reqwest::Client,
}

impl Servicio {
    async fn get(&self, ruta: &str) -> (StatusCode, Value) {
        let r = self
            .http
            .get(format!("{}{ruta}", self.url))
            .send()
            .await
            .unwrap();
        Self::revisar(r).await
    }

    async fn post(&self, ruta: &str, cuerpo: String) -> (StatusCode, Value) {
        let r = self
            .http
            .post(format!("{}{ruta}", self.url))
            .body(cuerpo)
            .send()
            .await
            .unwrap();
        Self::revisar(r).await
    }

    async fn revisar(r: reqwest::Response) -> (StatusCode, Value) {
        let h = r.headers();
        assert_eq!(h["content-security-policy"], CSP);
        assert_eq!(h["x-content-type-options"], "nosniff");
        let s = r.status();
        let t = r.text().await.unwrap();
        assert!(!t.contains(CLAVE));
        (s, serde_json::from_str(&t).unwrap_or(Value::Null))
    }

    async fn ok(&self, ruta: &str) -> Value {
        let (s, v) = self.get(ruta).await;
        assert_eq!(s, StatusCode::OK, "{ruta}: {v}");
        v
    }

    async fn armar(&self) -> Value {
        let (s, v) = self.post("/armar", String::new()).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        v
    }
}

/// Arranca el servicio. `Err` con lo que escribió si terminó solo (salvo por un puerto ocupado).
async fn intentar(
    dir: &Path,
    rpc: u16,
    inicial: &OutPoint,
    red: &str,
    extra: &str,
    nombre: &str,
) -> Result<Servicio, String> {
    for _ in 0..INTENTOS_PUERTO {
        let web = puerto_libre();
        let cfg = dir.join(format!("{nombre}.toml"));
        std::fs::write(&cfg, config(dir, red, web, rpc, inicial, extra)).unwrap();
        let log = dir.join(format!("{nombre}.log"));
        let salida = std::fs::File::create(&log).unwrap();
        let hijo = Command::new(env!("CARGO_BIN_EXE_quantic-l2-servicio"))
            .arg("--config")
            .arg(&cfg)
            .stdout(salida.try_clone().unwrap())
            .stderr(salida)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let mut s = Servicio {
            _p: Proceso(hijo),
            url: format!("http://127.0.0.1:{web}"),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        };
        let fin = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(Some(_)) = s._p.0.try_wait() {
                let t = std::fs::read_to_string(&log).unwrap_or_default();
                if dice_puerto_ocupado(&t) {
                    break;
                }
                return Err(t);
            }
            if s.http.get(format!("{}/estado", s.url)).send().await.is_ok() {
                return Ok(s);
            }
            assert!(Instant::now() < fin, "el servicio no respondió");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let _ = s._p.0.wait();
    }
    panic!("sin puerto libre para el servicio");
}

async fn arrancar(dir: &Path, rpc: u16, inicial: &OutPoint) -> Servicio {
    intentar(dir, rpc, inicial, "regtest", "", "servicio")
        .await
        .unwrap()
}

struct Cadena<'a> {
    n: &'a Nodo,
    cartera: Cartera,
    minero: String,
}

impl Cadena<'_> {
    async fn minar(&self, k: u64) {
        self.n.minar(k, &self.minero).await;
    }

    async fn pagar(&mut self, compromiso: Hash48, monto: u64) -> OutPoint {
        let a = address::encode(ChainParams::regtest().hrp, &compromiso).unwrap();
        let envio = self
            .cartera
            .preparar_envio(&self.n.rpc, &a, monto, None)
            .await
            .unwrap();
        cartera::enviar(&self.n.rpc, &envio).await.unwrap();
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
    }

    async fn valor(&self, o: &OutPoint) -> Option<u64> {
        let v = self
            .n
            .rpc(
                "gettxout",
                vec![json!(hex::encode(o.txid.0)), json!(o.vout), json!(false)],
            )
            .await;
        v["value"].as_u64()
    }
}

fn hx(f: &Firmada) -> String {
    hex::encode(codigo::firmada_a_bytes(f))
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

#[tokio::test(flavor = "multi_thread")]
async fn de_punta_a_punta_con_cortes_y_reconstruccion() {
    let dir = Carpeta::new("punta");
    let extra = format!(
        "rpcauth = ['{}']\nrpcwhitelist = ['l2:{}']\ntxindex = true\n",
        rpcauth("l2"),
        METODOS.join(",")
    );
    let n = Nodo::arrancar_libre(&quanticd(), &dir.0, puerto_libre(), &extra).await;
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let minero = c.texto(&c.direcciones()[0]).unwrap();
    let destino = c.direcciones()[1].commitment;
    let mut cad = Cadena {
        n: &n,
        cartera: c,
        minero,
    };
    cad.minar(110).await;
    let p = params();
    let fed = p.id();
    let inicial = cad.pagar(p.compromiso_puente(), QTIC).await;
    cad.minar(1).await;

    // Se niega a arrancar en testnet, en mainnet y fuera de loopback.
    for (red, extra, dice) in [
        ("testnet", "", "solo funciona en regtest"),
        ("mainnet", "", "mainnet"),
        (
            "regtest",
            "escuchar_fuera_de_localhost = true\n",
            "solo escucha en loopback",
        ),
    ] {
        let cfg = dir.0.join("mala.toml");
        let mut t = config(&dir.0, red, puerto_libre(), n.rpc_port, &inicial, extra);
        if !extra.is_empty() {
            t = t.replace("escuchar = '127.0.0.1:", "escuchar = '0.0.0.0:");
        }
        std::fs::write(&cfg, t).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_quantic-l2-servicio"))
            .arg("--config")
            .arg(&cfg)
            .output()
            .unwrap();
        assert!(!o.status.success());
        let e = String::from_utf8_lossy(&o.stderr);
        assert!(e.contains(dice), "{red}: {e}");
    }

    // Tampoco con firmantes que no son de la federación, con menos de k, o con una salida
    // inicial que no es la salida puente.
    let firmantes = dir.0.join("firmantes");
    let buenas = std::fs::read_to_string(&firmantes).unwrap();
    let otro = cad.pagar(p.compromiso_deposito(&id(201)), QTIC).await;
    cad.minar(1).await;
    for (semillas, inicio, dice) in [
        (
            format!("{buenas}{}\n", hex::encode([101u8; 32])),
            inicial,
            "no es de la federación",
        ),
        (
            buenas.lines().take(10).map(|l| format!("{l}\n")).collect(),
            inicial,
            "hacen falta 11",
        ),
        (buenas.clone(), otro, "no paga a la salida puente"),
    ] {
        std::fs::write(&firmantes, semillas).unwrap();
        let e = intentar(&dir.0, n.rpc_port, &inicio, "regtest", "", "mal")
            .await
            .err()
            .unwrap();
        assert!(e.contains(dice), "{e}");
    }
    std::fs::write(&firmantes, buenas).unwrap();

    let s = arrancar(&dir.0, n.rpc_port, &inicial).await;
    // Una segunda instancia sobre la misma carpeta de datos no arranca.
    let e = intentar(&dir.0, n.rpc_port, &inicial, "regtest", "", "segunda")
        .await
        .err()
        .unwrap();
    assert!(e.contains("otra instancia ya usa la carpeta"), "{e}");
    let e = s.ok("/estado").await;
    assert_eq!(e["red"], "regtest");
    assert!(e["aviso"].as_str().unwrap().contains("no tienen valor"));
    assert_eq!(e["lote"], Value::Null);

    // Entradas inválidas.
    assert_eq!(s.post("/tx", "zz".into()).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(s.post("/tx", "00".into()).await.0, StatusCode::BAD_REQUEST);
    // Con su propio cliente: el servicio corta la conexión sin leer el resto del cuerpo, y esa
    // conexión no se puede reutilizar.
    let grande = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{}/tx", s.url))
        .body("ab".repeat(MAX_CUERPO))
        .send()
        .await
        .unwrap();
    assert_eq!(grande.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(s.get("/cuenta/xyz").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(s.get("/lote/abc").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(s.get("/lote/0").await.0, StatusCode::NOT_FOUND);
    assert_eq!(s.get("/otra").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        s.post("/deposito", "{}".into()).await.0,
        StatusCode::BAD_REQUEST
    );
    // Un depósito acreditado por la API no vale: solo los acredita el lote.
    let falso = Firmada {
        tx: Tx::Deposito {
            a: id(201),
            origen: inicial,
            monto: QTIC,
        },
        firma: None,
    };
    assert_eq!(s.post("/tx", hx(&falso)).await.0, StatusCode::BAD_REQUEST);

    // Depósito y barrido.
    let origen = cad.pagar(p.compromiso_deposito(&id(201)), 3 * QTIC).await;
    let pide = |o: &OutPoint, cuenta: &Hash48| {
        json!({
            "origen": format!("{}:{}", hex::encode(o.txid.0), o.vout),
            "cuenta": hex::encode(cuenta.0),
        })
        .to_string()
    };
    // Todavía en la mempool: no.
    assert_eq!(
        s.post("/deposito", pide(&origen, &id(201))).await.0,
        StatusCode::BAD_REQUEST
    );
    cad.minar(1).await;
    // De otra cuenta: no.
    assert_eq!(
        s.post("/deposito", pide(&origen, &id(202))).await.0,
        StatusCode::BAD_REQUEST
    );
    let (st, v) = s.post("/deposito", pide(&origen, &id(201))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["valor"], 3 * QTIC);
    assert_eq!(
        s.post("/deposito", pide(&origen, &id(201))).await.0,
        StatusCode::BAD_REQUEST,
        "repetido"
    );
    assert_eq!(s.armar().await["lote"], 0);
    cad.minar(1).await;
    assert_eq!(s.ok("/estado").await["barridos"], 1);
    // Con 29 confirmaciones no acredita; con 30, sí.
    cad.minar(28).await;
    assert_eq!(s.armar().await["lote"], Value::Null);
    cad.minar(1).await;
    assert_eq!(s.armar().await["lote"], 1);
    cad.minar(1).await;
    let cuenta = |n: u8| format!("/cuenta/{}", hex::encode(id(n).0));
    assert_eq!(s.ok(&cuenta(201)).await["saldo"], 3 * QTIC);

    // Transferencia y retiro, y lo que no vale sobre las pendientes.
    let t1 = pago(201, 202, QTIC, 0, &fed);
    let r1 = Firmada::firmar(
        Tx::Retiro {
            de: id(202),
            destino,
            monto: QTIC / 2,
            tarifa: 1_000,
            nonce: 0,
        },
        &llave(202),
        &fed,
    )
    .unwrap();
    assert_eq!(s.post("/tx", hx(&t1)).await.0, StatusCode::OK);
    assert_eq!(s.post("/tx", hx(&r1)).await.0, StatusCode::OK);
    assert_eq!(
        s.post("/tx", hx(&t1)).await.0,
        StatusCode::BAD_REQUEST,
        "repetida"
    );
    let de_mas = pago(201, 203, 5 * QTIC, 1, &fed);
    assert_eq!(s.post("/tx", hx(&de_mas)).await.0, StatusCode::BAD_REQUEST);
    let otra_fed = pago(201, 203, QTIC, 1, &Hash48([7; 48]));
    assert_eq!(
        s.post("/tx", hx(&otra_fed)).await.0,
        StatusCode::BAD_REQUEST
    );

    // Corte con las dos pendientes: vuelven al arrancar.
    drop(s);
    let s = arrancar(&dir.0, n.rpc_port, &inicial).await;
    let e = s.ok("/estado").await;
    assert_eq!(
        (e["lote"].clone(), e["pendientes"].clone()),
        (json!(1), json!(2))
    );
    let l2 = s.armar().await;
    assert_eq!(l2["lote"], 2);
    cad.minar(1).await;
    let pagado = OutPoint {
        txid: Hash48::from_slice(&hex::decode(l2["txid"].as_str().unwrap()).unwrap()).unwrap(),
        vout: 0,
    };
    assert_eq!(cad.valor(&pagado).await, Some(QTIC / 2));
    assert_eq!(s.ok(&cuenta(202)).await["saldo"], QTIC / 2 - 1_000);

    // Corte justo después de guardar un lote y antes de mandarlo al nodo: se arma aquí con
    // las mismas llaves, se guarda en la carpeta del servicio y no se publica.
    drop(s);
    let h = PorRpc(&n.rpc);
    let datos = dir.0.join("datos");
    let mut propio = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
    for k in 0..3 {
        let b = std::fs::read(datos.join("lotes").join(format!("{k:08}.bin"))).unwrap();
        propio
            .reaplicar(&codigo::publicacion_de_bytes(&b).unwrap(), &h)
            .unwrap();
    }
    let tasa = Cartera::tasa_minima(&n.rpc).await.unwrap();
    let prop = propio
        .proponer(vec![pago(201, 203, QTIC / 4, 1, &fed)], &[], &h, tasa)
        .unwrap();
    let firmas: Vec<_> = (1..=11)
        .map(|k| prop.gasto.firmar(&llave(k)).unwrap())
        .collect();
    let tx3 = prop.gasto.completar(&firmas).unwrap();
    let pub3 = prop.publicacion(tx3.clone());
    std::fs::write(
        datos.join("lotes").join("00000003.bin"),
        codigo::publicacion_a_bytes(&pub3),
    )
    .unwrap();
    assert_eq!(h.confirmaciones(&ids::txid(&tx3)), None);
    let s = arrancar(&dir.0, n.rpc_port, &inicial).await;
    let e = s.ok("/estado").await;
    assert_eq!(e["lote"], 3);
    assert!(e["lotes_en_vuelo"].as_u64().unwrap() >= 1, "{e}");
    let v = n
        .rpc(
            "getrawtransaction",
            vec![json!(hex::encode(ids::txid(&tx3).0)), json!(true)],
        )
        .await;
    assert_eq!(
        v["in_mempool"], true,
        "el servicio volvió a mandar el lote 3"
    );
    cad.minar(1).await;
    assert_eq!(s.ok(&cuenta(203)).await["saldo"], QTIC / 4);

    // Con 20 confirmaciones una reorganización de MAX_REORG bloques todavía puede sacar el lote
    // 3: el servicio lo sigue vigilando.
    cad.minar(19).await;
    drop(s);
    let s = arrancar(&dir.0, n.rpc_port, &inicial).await;
    assert_eq!(h.confirmaciones(&ids::txid(&tx3)), Some(20));
    let e = s.ok("/estado").await;
    assert!(e["lotes_en_vuelo"].as_u64().unwrap() >= 1, "{e}");

    // Reconstrucción desde lo publicado, por alguien que no tiene la carpeta del servicio.
    cad.minar(1).await;
    let mut v = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
    for k in 0..=3 {
        let l = s.ok(&format!("/lote/{k}")).await;
        let b = hex::decode(l["hex"].as_str().unwrap()).unwrap();
        v.verificar(&codigo::publicacion_de_bytes(&b).unwrap(), &h)
            .unwrap();
    }
    let e = s.ok("/estado").await;
    assert_eq!(e["raiz_estado"], hex::encode(v.estado().raiz().0));
    let (o, valor) = v.vigente();
    assert_eq!(e["puente"], format!("{}:{}", hex::encode(o.txid.0), o.vout));
    assert_eq!(cad.valor(&o).await, Some(valor));
    assert!(v.solvente_con(valor));
    assert_eq!(e["deuda"], v.deuda().to_string());
    assert_eq!(
        v.deuda(),
        u128::from(3 * QTIC - QTIC / 2),
        "lo depositado menos lo retirado"
    );

    // El lote 3 ya tiene 21 confirmaciones, más que MAX_REORG: al arrancar, el servicio olvida
    // todos los lotes (son firmes), pero los sigue sirviendo desde el disco.
    drop(s);
    let s = arrancar(&dir.0, n.rpc_port, &inicial).await;
    let e = s.ok("/estado").await;
    assert_eq!(
        (e["lote"].clone(), e["lotes_en_vuelo"].clone()),
        (json!(3), json!(0))
    );
    assert_eq!(e["raiz_estado"], hex::encode(v.estado().raiz().0));
    for k in 0..=3 {
        assert_eq!(
            s.ok(&format!("/lote/{k}")).await["hex"],
            hex::encode(std::fs::read(datos.join("lotes").join(format!("{k:08}.bin"))).unwrap())
        );
    }

    // El arranque lee los lotes de a uno: con una copia de la carpeta, el mismo estado; con un
    // lote dañado, uno que falta o dos cambiados de lugar, no arranca.
    let copia = |nombre: &str| {
        let c = Carpeta::new(nombre);
        copiar(&datos, &c.0.join("datos"));
        c
    };
    let c = copia("arranque-igual");
    let otro = intentar(&c.0, n.rpc_port, &inicial, "regtest", "", "copia")
        .await
        .unwrap();
    let mismo = otro.ok("/estado").await;
    for k in [
        "lote",
        "lotes_en_vuelo",
        "raiz_estado",
        "puente",
        "deuda",
        "pendientes",
    ] {
        assert_eq!(mismo[k], e[k], "{k}");
    }
    drop(otro);
    let lote = |c: &Carpeta, k: u64| c.0.join("datos").join("lotes").join(format!("{k:08}.bin"));
    let no_arranca = async |c: &Carpeta, dice: &str| {
        let t = intentar(&c.0, n.rpc_port, &inicial, "regtest", "", "copia")
            .await
            .err()
            .expect("arrancó");
        assert!(t.contains(dice), "{dice}: {t}");
    };
    let c = copia("arranque-danado");
    let mut b = std::fs::read(lote(&c, 2)).unwrap();
    b.truncate(b.len() / 2);
    std::fs::write(lote(&c, 2), b).unwrap();
    no_arranca(&c, "lote 2 mal formado").await;
    let c = copia("arranque-falta");
    std::fs::remove_file(lote(&c, 1)).unwrap();
    no_arranca(&c, "faltan lotes").await;
    let c = copia("arranque-desordenado");
    std::fs::rename(lote(&c, 1), c.0.join("uno")).unwrap();
    std::fs::rename(lote(&c, 2), lote(&c, 1)).unwrap();
    std::fs::rename(c.0.join("uno"), lote(&c, 2)).unwrap();
    no_arranca(&c, "no se puede volver a aplicar").await;

    // Límite de peticiones por IP: otra instancia de solo lectura con un límite de 5.
    drop(s);
    let r = intentar(
        &dir.0,
        n.rpc_port,
        &inicial,
        "regtest",
        "peticiones_por_minuto = 5\n",
        "limitado",
    )
    .await
    .unwrap();
    let mut codigos = Vec::new();
    for _ in 0..7 {
        codigos.push(r.get("/estado").await.0);
    }
    // La espera de arranque ya hizo una petición.
    assert!(
        codigos[..4].iter().all(|c| *c == StatusCode::OK),
        "{codigos:?}"
    );
    assert_eq!(codigos[6], StatusCode::TOO_MANY_REQUESTS, "{codigos:?}");
}

/// Una reorganización con transacciones pendientes: el lote 2 se confirma en una rama, otra
/// rama más larga lo deja fuera, y el servicio (conectado a un nodo que cambia de rama) tiene
/// que recalcular las pendientes y seguir con el estado correcto.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn una_reorganizacion_deja_el_estado_correcto() {
    let extra = format!(
        "rpcauth = ['{}']\nrpcwhitelist = ['l2:{}']\ntxindex = true\n",
        rpcauth("l2"),
        METODOS.join(",")
    );
    let q = quanticd();
    let red = Red::arrancar(q.to_str().unwrap(), "l2-reorg", &extra).await;
    let todos = [0, 1, 2, 3];
    let n = &red.nodos[0];
    let c = Cartera::new(ChainParams::regtest(), FRASE, "", 0).unwrap();
    let minero = c.texto(&c.direcciones()[0]).unwrap();
    let mut cad = Cadena {
        n,
        cartera: c,
        minero: minero.clone(),
    };
    red.minar(0, 110, &minero, &todos).await;
    let p = params();
    let fed = p.id();
    let inicial = cad.pagar(p.compromiso_puente(), QTIC).await;
    red.minar(0, 1, &minero, &todos).await;
    let dir = Carpeta::new("reorg");
    let s = arrancar(&dir.0, n.rpc_port, &inicial).await;

    // Depósito, barrido y acreditación, como en la prueba de punta a punta.
    let origen = cad.pagar(p.compromiso_deposito(&id(201)), 3 * QTIC).await;
    red.minar(0, 1, &minero, &todos).await;
    let pide = json!({
        "origen": format!("{}:{}", hex::encode(origen.txid.0), origen.vout),
        "cuenta": hex::encode(id(201).0),
    })
    .to_string();
    assert_eq!(s.post("/deposito", pide).await.0, StatusCode::OK);
    assert_eq!(s.armar().await["lote"], 0);
    red.minar(0, 30, &minero, &todos).await;
    assert_eq!(s.armar().await["lote"], 1);
    red.minar(0, 1, &minero, &todos).await;
    let cuenta = |k: u8| format!("/cuenta/{}", hex::encode(id(k).0));
    assert_eq!(s.ok(&cuenta(201)).await["saldo"], 3 * QTIC);

    // Dos pendientes, y la red se parte.
    for (a, nonce) in [(202, 0), (203, 1)] {
        let (st, v) = s
            .post("/tx", hx(&pago(201, a, QTIC / 2, nonce, &fed)))
            .await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }
    red.partir().await;
    // Rama de n0 y n1: el lote 2 (con las dos) se confirma, y entra otra pendiente.
    let l2 = s.armar().await;
    assert_eq!(l2["lote"], 2);
    let txid2 = l2["txid"].as_str().unwrap().to_string();
    red.minar(0, 1, &minero, &[0, 1]).await;
    let t3 = pago(201, 202, 1_000, 2, &fed);
    assert_eq!(s.post("/tx", hx(&t3)).await.0, StatusCode::OK);
    let antes = s.ok("/estado").await;
    assert_eq!(antes["pendientes"], 1);
    // Rama de n2 y n3, más larga y sin el lote 2.
    let ganadora = red.minar(2, 3, &minero, &[2, 3]).await;
    red.unir().await;
    red.esperar_punta(&todos, &ganadora).await;

    // El servicio ve la punta nueva y recalcula las pendientes.
    let log = dir.0.join("servicio.log");
    let fin = Instant::now() + Duration::from_secs(60);
    while !std::fs::read_to_string(&log)
        .unwrap_or_default()
        .contains(&format!("punta nueva {ganadora}"))
    {
        assert!(Instant::now() < fin, "el servicio no vio la reorganización");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let despues = s.ok("/estado").await;
    for k in ["lote", "raiz_estado", "pendientes", "deuda"] {
        assert_eq!(despues[k], antes[k], "{k}");
    }
    assert_eq!(s.ok(&cuenta(202)).await["saldo"], QTIC / 2);
    // Las reglas siguen igual sobre el estado recalculado: la misma, otra vez, no; otra con
    // el nonce 2, no; con el 3, sí.
    assert_eq!(s.post("/tx", hx(&t3)).await.0, StatusCode::BAD_REQUEST);
    let otra2 = pago(201, 203, 2_000, 2, &fed);
    assert_eq!(s.post("/tx", hx(&otra2)).await.0, StatusCode::BAD_REQUEST);
    let t4 = pago(201, 203, 2_000, 3, &fed);
    assert_eq!(s.post("/tx", hx(&t4)).await.0, StatusCode::OK);

    // El lote 2 volvió a la mempool (lo devuelve el nodo o lo republica el servicio) y se
    // confirma en la rama nueva; el lote 3 lleva las dos pendientes.
    let fin = Instant::now() + Duration::from_secs(60);
    loop {
        let v = n
            .rpc("getrawtransaction", vec![json!(txid2), json!(true)])
            .await;
        if v["in_mempool"] == json!(true) {
            break;
        }
        assert!(
            Instant::now() < fin,
            "el lote 2 no volvió a la mempool: {v}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    red.minar(0, 1, &minero, &todos).await;
    assert_eq!(s.armar().await["lote"], 3);
    red.minar(0, 1, &minero, &todos).await;
    assert_eq!(s.ok(&cuenta(202)).await["saldo"], QTIC / 2 + 1_000);
    assert_eq!(s.ok(&cuenta(203)).await["saldo"], QTIC / 2 + 2_000);
    assert_eq!(
        s.ok(&cuenta(201)).await["saldo"],
        3 * QTIC - QTIC - 1_000 - 2_000 - 4 * 1_000
    );
    assert_eq!(s.ok("/estado").await["pendientes"], 0);

    // Y coincide con lo que reconstruye cualquiera desde lo publicado.
    let h = PorRpc(&n.rpc);
    let mut v = Puente::nuevo(params(), ChainParams::regtest(), (inicial, QTIC)).unwrap();
    for k in 0..=3 {
        let l = s.ok(&format!("/lote/{k}")).await;
        let b = hex::decode(l["hex"].as_str().unwrap()).unwrap();
        v.reaplicar(&codigo::publicacion_de_bytes(&b).unwrap(), &h)
            .unwrap();
    }
    assert_eq!(
        s.ok("/estado").await["raiz_estado"],
        hex::encode(v.estado().raiz().0)
    );
}
