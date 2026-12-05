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

/// Lo que el nodo expone.
pub trait RpcBackend: Send + Sync + 'static {
    /// Ejecuta un método.
    fn call(&self, method: &str, params: &[Value]) -> Result<Value, RpcError>;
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
    let resp = match st.backend.call(&req.method, &req.params) {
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
