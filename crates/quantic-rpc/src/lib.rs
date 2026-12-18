//! JSON-RPC 2.0 sobre HTTP. El nodo implementa [`RpcBackend`]; este crate solo enruta,
//! autentica y serializa.
//!
//! Métodos al lanzamiento:
//! `getblockchaininfo`, `getblock`, `getrawtransaction`, `sendrawtransaction`,
//! `estimatefee`, `getmempoolinfo`, `getpeerinfo`, `getcheckpointstatus`,
//! `getauxblock` / `submitauxblock` (minería fusionada), `getsafemode`.
#![forbid(unsafe_code)]

use std::{net::SocketAddr, sync::Arc};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

/// Petición JSON-RPC.
#[derive(Debug, Deserialize)]
pub struct Request {
    /// Identificador del cliente.
    pub id: Value,
    /// Método.
    pub method: String,
    /// Parámetros posicionales.
    #[serde(default)]
    pub params: Vec<Value>,
}

/// Respuesta JSON-RPC.
#[derive(Debug, Serialize)]
pub struct Response {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

/// Error de método.
#[derive(Debug)]
pub struct RpcError {
    /// Código JSON-RPC.
    pub code: i64,
    /// Mensaje.
    pub message: String,
}

impl RpcError {
    /// Método inexistente.
    pub fn not_found(m: &str) -> Self {
        Self {
            code: -32601,
            message: format!("método desconocido: {m}"),
        }
    }
    /// Parámetros inválidos.
    pub fn invalid(msg: impl Into<String>) -> Self {
        Self {
            code: -32602,
            message: msg.into(),
        }
    }
}

/// Respuesta de un método que espera (long polling) sin ocupar un hilo.
pub type RpcFuture = std::pin::Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send>>;

/// Lo que el nodo expone.
pub trait RpcBackend: Send + Sync + 'static {
    /// Ejecuta un método.
    fn call(&self, method: &str, params: &[Value]) -> Result<Value, RpcError>;
    /// Métodos que esperan (como `waitfornewblock`): `Some` con la espera, que no bloquea el
    /// servidor. `None` (por defecto): el método va por [`Self::call`].
    fn call_async(&self, _method: &str, _params: &[Value]) -> Option<RpcFuture> {
        None
    }
}

struct AppState {
    backend: Arc<dyn RpcBackend>,
    token: String,
}

async fn handle(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<Request>,
) -> Result<Json<Response>, StatusCode> {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let expected = format!("Bearer {}", st.token);
    if !bool::from(auth.as_bytes().ct_eq(expected.as_bytes())) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let r = match st.backend.call_async(&req.method, &req.params) {
        Some(f) => f.await,
        None => st.backend.call(&req.method, &req.params),
    };
    let resp = match r {
        Ok(v) => Response {
            jsonrpc: "2.0",
            id: req.id,
            result: Some(v),
            error: None,
        },
        Err(e) => Response {
            jsonrpc: "2.0",
            id: req.id,
            result: None,
            error: Some(json!({"code": e.code, "message": e.message})),
        },
    };
    Ok(Json(resp))
}

/// Router listo para servir.
pub fn router(backend: Arc<dyn RpcBackend>, token: String) -> Router {
    Router::new()
        .route("/", post(handle))
        .with_state(Arc::new(AppState { backend, token }))
}

/// Sirve en `addr` (por defecto 127.0.0.1:9734).
pub async fn serve(
    addr: SocketAddr,
    backend: Arc<dyn RpcBackend>,
    token: String,
) -> std::io::Result<()> {
    if !addr.ip().is_loopback() {
        tracing::warn!(%addr, "RPC expuesto fuera de localhost: use un proxy TLS");
    }
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, router(backend, token)).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    struct Eco;

    impl RpcBackend for Eco {
        fn call(&self, method: &str, params: &[Value]) -> Result<Value, RpcError> {
            match method {
                "eco" => Ok(json!(params)),
                "falla" => Err(RpcError::invalid("motivo")),
                m => Err(RpcError::not_found(m)),
            }
        }
        fn call_async(&self, method: &str, _: &[Value]) -> Option<RpcFuture> {
            (method == "espera").then(|| -> RpcFuture {
                Box::pin(async {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    Ok(json!("listo"))
                })
            })
        }
    }

    /// Una espera larga no bloquea el servidor: otras peticiones se responden mientras tanto.
    #[tokio::test(flavor = "current_thread")]
    async fn una_espera_no_bloquea_las_demas() {
        let a = server().await;
        let ok = Some("Bearer secreto");
        let espera =
            tokio::spawn(async move { post(a, ok, r#"{"id":1,"method":"espera"}"#).await });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let t = std::time::Instant::now();
        let (code, _) = post(a, ok, ECO).await;
        assert_eq!(code, 200);
        assert!(t.elapsed() < std::time::Duration::from_millis(250));
        let (code, body) = espera.await.unwrap();
        assert_eq!(code, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["result"],
            "listo"
        );
        // Sin token, una espera también da 401 (no llega al método).
        assert_eq!(post(a, None, r#"{"id":1,"method":"espera"}"#).await.0, 401);
    }

    /// Sirve en un puerto libre de localhost y devuelve la dirección.
    async fn server() -> SocketAddr {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(l, router(Arc::new(Eco), "secreto".into()))
                .await
                .unwrap();
        });
        addr
    }

    /// POST crudo por HTTP/1.1. Devuelve (código, cuerpo).
    async fn post(addr: SocketAddr, auth: Option<&str>, body: &str) -> (u16, String) {
        let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
        let auth = auth.map_or(String::new(), |a| format!("Authorization: {a}\r\n"));
        let req = format!(
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n{auth}\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        let code = out[9..12].parse().unwrap();
        let body = out.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (code, body)
    }

    const ECO: &str = r#"{"jsonrpc":"2.0","id":7,"method":"eco","params":[1,"a",true]}"#;

    #[tokio::test]
    async fn token_correcto_responde_json_rpc() {
        let a = server().await;
        let (code, body) = post(a, Some("Bearer secreto"), ECO).await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            v,
            json!({"jsonrpc": "2.0", "id": 7, "result": [1, "a", true]})
        );
    }

    #[tokio::test]
    async fn sin_token_o_con_otro_da_401() {
        let a = server().await;
        for auth in [
            None,
            Some("Bearer otro"),
            Some("Bearer secret"),
            Some("Bearer secretoo"),
            Some("secreto"),
            Some("Basic secreto"),
            Some("Bearer "),
        ] {
            assert_eq!(post(a, auth, ECO).await.0, 401, "{auth:?}");
        }
    }

    #[tokio::test]
    async fn errores_del_metodo_van_en_el_cuerpo() {
        let a = server().await;
        let ok = Some("Bearer secreto");
        let (code, body) = post(a, ok, r#"{"id":"x","method":"falla"}"#).await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["id"], "x");
        assert_eq!(v["error"], json!({"code": -32602, "message": "motivo"}));
        assert!(v.get("result").is_none());
        let (_, body) = post(a, ok, r#"{"id":1,"method":"nada"}"#).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["error"]["code"], -32601);
        // Sin `params`: lista vacía.
        let (_, body) = post(a, ok, r#"{"id":1,"method":"eco"}"#).await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["result"],
            json!([])
        );
    }

    #[tokio::test]
    async fn json_mal_formado_se_rechaza_sin_llamar_al_nodo() {
        let a = server().await;
        let (code, _) = post(a, Some("Bearer secreto"), "{no es json").await;
        assert!((400..500).contains(&code), "{code}");
        let (code, _) = post(a, Some("Bearer secreto"), r#"{"id":1}"#).await;
        assert!((400..500).contains(&code), "sin método: {code}");
    }
}
