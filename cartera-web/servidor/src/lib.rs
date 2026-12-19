//! Servidor de la cartera web (`docs/cartera-web.md`). Entrega archivos fijos y reenvía al nodo
//! seis métodos con parámetros comprobados. No recibe llaves, no guarda nada y no anota quién
//! consultó qué.
#![forbid(unsafe_code)]

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::Context;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use quantic_cli::rpc::Rpc;
use quantic_consensus::Network;
use quantic_web::{Error, Servidor, ServidorToml, Visitantes, cabeceras};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

/// Métodos del RPC que se reenvían: los de su `rpcwhitelist`.
pub const METODOS: [&str; 6] = [
    "getblockchaininfo",
    "getmempoolinfo",
    "estimatefee",
    "scanutxos",
    "scanhistory",
    "sendrawtransaction",
];
/// Direcciones por consulta: una cartera nueva usa 40.
const MAX_DIRECCIONES: usize = 400;
/// Tope del cuerpo: la tx estándar más grande, en hex, con margen.
const MAX_CUERPO: usize = 1024 * 1024;
/// Consultas al nodo a la vez.
const A_LA_VEZ: usize = 8;
const PLAZO: Duration = Duration::from_secs(30);

// 'wasm-unsafe-eval' solo permite compilar WebAssembly, no `eval`.
const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self'; \
                   style-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; \
                   frame-ancestors 'none'";

/// Lo único que se sirve.
const ARCHIVOS: [(&str, &str); 6] = [
    ("index.html", "text/html; charset=utf-8"),
    ("estilo.css", "text/css; charset=utf-8"),
    ("app.js", "text/javascript; charset=utf-8"),
    ("worker.js", "text/javascript; charset=utf-8"),
    ("nucleo.js", "text/javascript; charset=utf-8"),
    ("nucleo_bg.wasm", "application/wasm"),
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toml {
    archivos: PathBuf,
    servidor: ServidorToml,
}

/// Configuración comprobada.
pub struct Config {
    /// Carpeta que deja `cartera-web/compilar.sh`.
    pub archivos: PathBuf,
    /// Red, dónde escucha y acceso al nodo.
    pub servidor: Servidor,
}

impl Config {
    /// Lee y comprueba `ruta`.
    pub fn leer(ruta: &Path) -> anyhow::Result<Self> {
        let t = std::fs::read_to_string(ruta)
            .with_context(|| format!("no se pudo leer {}", ruta.display()))?;
        Self::de_texto(&t)
    }

    /// Comprueba una configuración en TOML.
    pub fn de_texto(texto: &str) -> anyhow::Result<Self> {
        let t: Toml = toml::from_str(texto)?;
        Ok(Self {
            archivos: t.archivos,
            // Abrir la cartera hace unas 4 consultas, y un envío, unas 10.
            servidor: t.servidor.comprobar("la cartera web", 60)?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Consulta {
    method: String,
    params: Vec<Value>,
}

fn es_hex(v: &Value, largo: impl Fn(usize) -> bool) -> bool {
    v.as_str().is_some_and(|s| {
        largo(s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Solo lo que pide la cartera, con esa forma exacta.
fn permitida(c: &Consulta) -> bool {
    match (c.method.as_str(), c.params.as_slice()) {
        ("getblockchaininfo" | "getmempoolinfo", []) => true,
        ("estimatefee", [n]) => *n == json!(6),
        ("scanutxos" | "scanhistory", [Value::Array(l)]) => {
            (1..=MAX_DIRECCIONES).contains(&l.len()) && l.iter().all(|x| es_hex(x, |n| n == 96))
        }
        ("sendrawtransaction", [tx]) => es_hex(tx, |n| n > 0 && n % 2 == 0),
        _ => false,
    }
}

struct Cartera {
    servidor: Servidor,
    rpc: Rpc,
    visitantes: Visitantes,
    turnos: Semaphore,
}

async fn consultar(
    State(s): State<Arc<Cartera>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Json(c): Json<Consulta>,
) -> Result<Json<Value>, Error> {
    s.visitantes.contar(par, &h)?;
    if !permitida(&c) {
        return Err(Error(StatusCode::BAD_REQUEST, "Consulta no permitida."));
    }
    let Ok(_turno) = s.turnos.try_acquire() else {
        return Err(Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "El servidor está ocupado. Pruebe en un momento.",
        ));
    };
    let r = tokio::time::timeout(PLAZO, async {
        // Una tx solo se difunde si el nodo sigue siendo de la red configurada.
        if c.method == "sendrawtransaction" {
            s.servidor.comprobar_nodo(&s.rpc).await?;
        }
        s.rpc.call_raw(&c.method, c.params).await
    })
    .await;
    match r {
        Ok(Ok(mut v)) => Ok(Json(match v["error"]["message"].as_str() {
            Some(m) => json!({ "error": { "message": m } }),
            None => json!({ "result": v["result"].take() }),
        })),
        Ok(Err(e)) => {
            // El error del cliente no trae los parámetros: no queda quién consultó.
            eprintln!("el nodo no respondió: {e:#}");
            Err(SIN_NODO)
        }
        Err(_) => {
            eprintln!("el nodo no contestó a tiempo");
            Err(SIN_NODO)
        }
    }
}

const SIN_NODO: Error = Error(
    StatusCode::BAD_GATEWAY,
    "El nodo no responde. Pruebe más tarde.",
);

/// Comprueba el nodo y atiende hasta que se corte el proceso.
pub async fn servir(cfg: Config) -> anyhow::Result<()> {
    let rpc = cfg.servidor.rpc()?;
    cfg.servidor.comprobar_nodo(&rpc).await?;
    let red = cfg.servidor.params.network;
    if red == Network::Testnet {
        eprintln!("{}", quantic_wallet::AVISO_TESTNET);
    }
    let mut app = Router::new()
        .route(
            "/estado",
            get(move || async move { Json(json!({ "red": red.name() })) }),
        )
        .route("/rpc", post(consultar));
    for (nombre, tipo) in ARCHIVOS {
        let ruta = cfg.archivos.join(nombre);
        // Se leen una vez, al arrancar: ninguna petición elige una ruta del disco.
        let b = Bytes::from(std::fs::read(&ruta).with_context(|| {
            format!(
                "falta {}: compile con cartera-web/compilar.sh",
                ruta.display()
            )
        })?);
        let m = get(move || async move { ([(header::CONTENT_TYPE, tipo)], b) });
        app = match nombre {
            "index.html" => app.route("/", m),
            _ => app.route(&format!("/{nombre}"), m),
        };
    }
    let escucha = tokio::net::TcpListener::bind(cfg.servidor.escuchar).await?;
    eprintln!(
        "Cartera web de {} en http://{}",
        red.name(),
        escucha.local_addr()?
    );
    let app = app
        .layer(DefaultBodyLimit::max(MAX_CUERPO))
        .with_state(Arc::new(Cartera {
            rpc,
            visitantes: Visitantes::new(&cfg.servidor),
            turnos: Semaphore::new(A_LA_VEZ),
            servidor: cfg.servidor,
        }))
        .layer(axum::middleware::map_response(|r| async {
            cabeceras(r, CSP)
        }));
    axum::serve(
        escucha,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn solo_pasan_las_consultas_de_la_cartera() {
        let c = |m: &str, p: Value| {
            permitida(&Consulta {
                method: m.into(),
                params: p.as_array().unwrap().clone(),
            })
        };
        let d = "ab".repeat(48);
        assert!(c("getblockchaininfo", json!([])));
        assert!(c("scanutxos", json!([[d]])));
        assert!(c("estimatefee", json!([6])));
        assert!(c("sendrawtransaction", json!(["00ff"])));
        for (m, p) in [
            ("stop", json!([])),
            ("generatetoaddress", json!([1, "x"])),
            ("importaddresses", json!([["x"]])),
            ("getblockchaininfo", json!([1])),
            ("estimatefee", json!([1_000_000])),
            ("scanutxos", json!([])),
            ("scanutxos", json!([[]])),
            ("scanutxos", json!([["ab"]])),
            ("scanutxos", json!([[d.to_uppercase()]])),
            ("scanhistory", json!([vec![&d; MAX_DIRECCIONES + 1]])),
            ("scanhistory", json!([[d], 1])),
            ("sendrawtransaction", json!(["0"])),
            ("sendrawtransaction", json!([""])),
            ("sendrawtransaction", json!(["zz"])),
            ("sendrawtransaction", json!([1])),
        ] {
            assert!(!c(m, p.clone()), "{m} {p}");
        }
    }

    #[test]
    fn el_ejemplo_es_valido_y_mainnet_no() {
        let t = include_str!("../cartera-web.testnet.toml.example");
        let c = Config::de_texto(t).unwrap();
        assert_eq!(c.servidor.params.network, Network::Testnet);
        let e = Config::de_texto(&t.replace("red = \"testnet\"", "red = \"mainnet\""));
        let e = e.err().unwrap().to_string();
        assert!(e.contains("no funciona en mainnet"), "{e}");
    }
}
