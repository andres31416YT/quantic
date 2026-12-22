//! JSON-RPC 2.0 sobre HTTP. El nodo implementa [`RpcBackend`]; este crate solo enruta,
//! autentica y serializa.
//!
//! Acceso ([`Auth`]): el token de la cookie (`Authorization: Bearer <token>`, o Basic con el
//! usuario `__cookie__`) puede todo; los usuarios de `rpcauth` (Basic `usuario:contraseña`,
//! guardados como sal y HMAC-SHA256, nunca la contraseña) pueden limitarse a una lista de
//! métodos. Comparaciones en tiempo constante; un fallo de autenticación espera 250 ms. Exige
//! `Content-Type: application/json` (un formulario de otro sitio no puede mandarlo sin
//! permiso del navegador), con tope de cuerpo, de lote y de peticiones a la vez.
//!
//! Métodos al lanzamiento:
//! `getblockchaininfo`, `getblock`, `getrawtransaction`, `sendrawtransaction`,
//! `estimatefee`, `getmempoolinfo`, `getpeerinfo`, `getcheckpointstatus`,
//! `getauxblock` / `submitauxblock` (minería fusionada), `getsafemode`.
#![forbid(unsafe_code)]

use std::{collections::BTreeSet, net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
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

/// Tope del cuerpo de una petición (bytes).
pub const MAX_BODY: usize = 16 * 1024 * 1024;
/// Tope de peticiones en un lote.
pub const MAX_BATCH: usize = 100;
/// Peticiones HTTP atendidas a la vez (un lote cuenta como una); más, 503.
pub const MAX_CONCURRENT: usize = 64;
/// Espera después de una autenticación fallida (frena la fuerza bruta sin bloquear a nadie).
pub const AUTH_FAIL_DELAY: Duration = Duration::from_millis(250);
/// Usuario de Basic que usa el token de la cookie (como Bitcoin Core).
pub const COOKIE_USER: &str = "__cookie__";

type HmacSha256 = Hmac<Sha256>;

/// HMAC-SHA256 de `password` con la clave `salt` (el formato `rpcauth` de Bitcoin Core).
pub fn rpcauth_hmac(salt: &str, password: &str) -> [u8; 32] {
    // HMAC acepta claves de cualquier largo.
    let mut m = <HmacSha256 as KeyInit>::new_from_slice(salt.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC acepta cualquier clave"));
    m.update(password.as_bytes());
    m.finalize().into_bytes().into()
}

/// Línea `rpcauth` para `user` con esta sal y contraseña: `usuario:sal$hmac`.
pub fn rpcauth_line(user: &str, salt: &str, password: &str) -> String {
    format!(
        "{user}:{salt}${}",
        hex::encode(rpcauth_hmac(salt, password))
    )
}

/// Usuario de `rpcauth`.
#[derive(Clone, Debug)]
pub struct RpcUser {
    /// Nombre.
    pub name: String,
    salt: String,
    hash: [u8; 32],
    /// Métodos permitidos (`None` = todos).
    pub whitelist: Option<BTreeSet<String>>,
}

impl RpcUser {
    /// Lee `usuario:sal$hmac` (hmac en hex, 64 caracteres). El nombre no puede tener `:` ni ser
    /// el de la cookie.
    pub fn parse(s: &str) -> Result<Self, String> {
        let (name, rest) = s
            .split_once(':')
            .ok_or("rpcauth: se espera usuario:sal$hmac")?;
        let (salt, h) = rest
            .split_once('$')
            .ok_or("rpcauth: se espera usuario:sal$hmac")?;
        if name.is_empty() || name == COOKIE_USER || salt.is_empty() {
            return Err(format!("rpcauth: usuario o sal inválidos ({name})"));
        }
        let hash: [u8; 32] = hex::decode(h)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| format!("rpcauth de {name}: el hmac son 64 caracteres hex"))?;
        Ok(Self {
            name: name.to_string(),
            salt: salt.to_string(),
            hash,
            whitelist: None,
        })
    }

    fn check(&self, password: &str) -> bool {
        bool::from(rpcauth_hmac(&self.salt, password).ct_eq(&self.hash))
    }
}

/// Quién puede llamar.
#[derive(Clone, Debug)]
pub struct Auth {
    token: String,
    users: Vec<RpcUser>,
}

/// Quién llamó.
enum Caller {
    Cookie,
    User(usize),
}

impl Auth {
    /// Solo el token de la cookie.
    pub fn cookie(token: String) -> Self {
        Self {
            token,
            users: Vec::new(),
        }
    }

    /// Con usuarios de `rpcauth` (nombres sin repetir) y sus listas de métodos
    /// (`usuario:método,método`; un usuario sin lista puede todo).
    pub fn new(token: String, rpcauth: &[String], whitelist: &[String]) -> Result<Self, String> {
        let mut users: Vec<RpcUser> = Vec::new();
        for l in rpcauth {
            let u = RpcUser::parse(l)?;
            if users.iter().any(|x| x.name == u.name) {
                return Err(format!("rpcauth: usuario repetido ({})", u.name));
            }
            users.push(u);
        }
        for l in whitelist {
            let (name, ms) = l
                .split_once(':')
                .ok_or("rpcwhitelist: se espera usuario:método,método")?;
            let u = users
                .iter_mut()
                .find(|u| u.name == name)
                .ok_or_else(|| format!("rpcwhitelist: {name} no está en rpcauth"))?;
            let set: BTreeSet<String> = ms
                .split(',')
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_string)
                .collect();
            u.whitelist.get_or_insert_with(BTreeSet::new).extend(set);
        }
        Ok(Self { token, users })
    }

    /// Usuarios de `rpcauth`.
    pub fn users(&self) -> &[RpcUser] {
        &self.users
    }

    fn verify(&self, header: &str) -> Option<Caller> {
        use base64::Engine;
        if let Some(t) = header.strip_prefix("Bearer ") {
            return bool::from(t.as_bytes().ct_eq(self.token.as_bytes())).then_some(Caller::Cookie);
        }
        let b = header.strip_prefix("Basic ")?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b.trim())
            .ok()?;
        let s = String::from_utf8(raw).ok()?;
        let (user, pass) = s.split_once(':')?;
        if user == COOKIE_USER {
            return bool::from(pass.as_bytes().ct_eq(self.token.as_bytes()))
                .then_some(Caller::Cookie);
        }
        let i = self.users.iter().position(|u| u.name == user)?;
        self.users[i].check(pass).then_some(Caller::User(i))
    }

    fn allowed(&self, c: &Caller, method: &str) -> bool {
        match c {
            Caller::Cookie => true,
            Caller::User(i) => self.users[*i]
                .whitelist
                .as_ref()
                .is_none_or(|w| w.contains(method)),
        }
    }
}

struct AppState {
    backend: Arc<dyn RpcBackend>,
    auth: Auth,
    slots: Arc<tokio::sync::Semaphore>,
}

fn response(id: Value, r: Result<Value, RpcError>) -> Response {
    match r {
        Ok(v) => Response {
            jsonrpc: "2.0",
            id,
            result: Some(v),
            error: None,
        },
        Err(e) => Response {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(json!({"code": e.code, "message": e.message})),
        },
    }
}

async fn run_one(st: &AppState, req: Result<Request, String>) -> Response {
    match req {
        Ok(req) => {
            let r = match st.backend.call_async(&req.method, &req.params) {
                Some(f) => f.await,
                None => st.backend.call(&req.method, &req.params),
            };
            response(req.id, r)
        }
        Err(m) => response(
            Value::Null,
            Err(RpcError {
                code: -32600,
                message: m,
            }),
        ),
    }
}

async fn handle(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, StatusCode> {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(caller) = st.auth.verify(auth) else {
        tokio::time::sleep(AUTH_FAIL_DELAY).await;
        return Err(StatusCode::UNAUTHORIZED);
    };
    let json_ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';')
                .next()
                .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
        });
    if !json_ct {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let Ok(_slot) = st.slots.clone().try_acquire_owned() else {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };
    let v: Value = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    let parse = |x: Value| serde_json::from_value::<Request>(x).map_err(|e| e.to_string());
    let (batch, reqs) = match v {
        Value::Array(a) => {
            if a.is_empty() || a.len() > MAX_BATCH {
                return Err(StatusCode::BAD_REQUEST);
            }
            (true, a.into_iter().map(parse).collect::<Vec<_>>())
        }
        // Una petición suelta mal formada se rechaza como antes, sin llegar al nodo; en un lote,
        // cada una mal formada lleva su error -32600.
        x => (
            false,
            vec![Ok(parse(x).map_err(|_| StatusCode::BAD_REQUEST)?)],
        ),
    };
    // Todo o nada: un método fuera de la lista del usuario rechaza la petición entera.
    if reqs
        .iter()
        .flatten()
        .any(|r| !st.auth.allowed(&caller, &r.method))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let mut out = Vec::with_capacity(reqs.len());
    for r in reqs {
        out.push(run_one(&st, r).await);
    }
    let v = if batch {
        serde_json::to_value(out)
    } else {
        serde_json::to_value(out.into_iter().next())
    };
    v.map(Json).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// Router listo para servir.
pub fn router(backend: Arc<dyn RpcBackend>, auth: Auth) -> Router {
    Router::new()
        .route("/", post(handle))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(Arc::new(AppState {
            backend,
            auth,
            slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT)),
        }))
}

/// Sirve en `addr` (por defecto 127.0.0.1:9734).
pub async fn serve(
    addr: SocketAddr,
    backend: Arc<dyn RpcBackend>,
    auth: Auth,
) -> std::io::Result<()> {
    serve_on(tokio::net::TcpListener::bind(addr).await?, backend, auth).await
}

/// Sirve en un puerto ya abierto. Así quien arranca el RPC puede abrir el puerto antes y
/// detenerse si no puede, en vez de enterarse después (`quanticd`, #119).
pub async fn serve_on(
    listener: tokio::net::TcpListener,
    backend: Arc<dyn RpcBackend>,
    auth: Auth,
) -> std::io::Result<()> {
    let addr = listener.local_addr()?;
    if !addr.ip().is_loopback() {
        tracing::warn!(%addr, "RPC expuesto fuera de localhost: use un proxy TLS");
    }
    axum::serve(listener, router(backend, auth)).await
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
            axum::serve(l, router(Arc::new(Eco), Auth::cookie("secreto".into())))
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

    async fn server_con(auth: Auth) -> SocketAddr {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(l, router(Arc::new(Eco), auth)).await.unwrap();
        });
        addr
    }

    fn basic(user: &str, pass: &str) -> String {
        use base64::Engine;
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"))
        )
    }

    fn usuarios() -> Auth {
        Auth::new(
            "secreto".into(),
            &[
                rpcauth_line("operador", "sal1", "clave-op"),
                rpcauth_line("lector", "sal2", "clave-lec"),
            ],
            &["lector:eco, falla".into()],
        )
        .unwrap()
    }

    /// rpcauth: contraseña correcta, incorrecta, usuario desconocido y la cookie por Basic.
    #[tokio::test]
    async fn rpcauth_y_cookie() {
        let a = server_con(usuarios()).await;
        assert_eq!(
            post(a, Some(&basic("operador", "clave-op")), ECO).await.0,
            200
        );
        assert_eq!(post(a, Some(&basic("operador", "otra")), ECO).await.0, 401);
        assert_eq!(post(a, Some(&basic("nadie", "clave-op")), ECO).await.0, 401);
        assert_eq!(
            post(a, Some(&basic(COOKIE_USER, "secreto")), ECO).await.0,
            200
        );
        assert_eq!(post(a, Some("Bearer secreto"), ECO).await.0, 200);
        assert_eq!(post(a, Some("Bearer clave-op"), ECO).await.0, 401);
        // Un fallo espera AUTH_FAIL_DELAY.
        let t = std::time::Instant::now();
        assert_eq!(post(a, Some("Bearer mal"), ECO).await.0, 401);
        assert!(t.elapsed() >= AUTH_FAIL_DELAY);
    }

    /// Lista blanca: 403 por un método fuera de la lista, también dentro de un lote (todo o
    /// nada); quien no tiene lista (y la cookie) puede todo.
    #[tokio::test]
    async fn metodo_fuera_de_la_lista_da_403() {
        let a = server_con(usuarios()).await;
        let lector = basic("lector", "clave-lec");
        assert_eq!(post(a, Some(&lector), ECO).await.0, 200);
        let otro = r#"{"id":1,"method":"espera"}"#;
        assert_eq!(post(a, Some(&lector), otro).await.0, 403);
        let lote = format!("[{ECO},{otro}]");
        assert_eq!(post(a, Some(&lector), &lote).await.0, 403);
        assert_eq!(
            post(a, Some(&basic("operador", "clave-op")), otro).await.0,
            200
        );
        assert_eq!(post(a, Some("Bearer secreto"), &lote).await.0, 200);
    }

    /// Lote mixto: cada respuesta con su id, en orden; los errores (método desconocido, petición
    /// mal formada) no cortan el resto. Lote vacío o de más de MAX_BATCH: 400.
    #[tokio::test]
    async fn lote_mixto() {
        let a = server_con(usuarios()).await;
        let ok = Some("Bearer secreto");
        let lote = r#"[{"id":1,"method":"eco","params":[1]},{"id":2,"method":"no-existe"},{"id":3},{"id":4,"method":"falla"}]"#;
        let (code, body) = post(a, ok, lote).await;
        assert_eq!(code, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let v = v.as_array().unwrap();
        assert_eq!(v.len(), 4);
        assert_eq!(v[0]["id"], 1);
        assert_eq!(v[0]["result"], json!([1]));
        assert_eq!(v[1]["error"]["code"], -32601);
        assert_eq!(v[2]["error"]["code"], -32600);
        assert_eq!(v[3]["id"], 4);
        assert_eq!(v[3]["error"]["message"], "motivo");
        assert_eq!(post(a, ok, "[]").await.0, 400);
        let grande = format!("[{}]", vec![ECO; MAX_BATCH + 1].join(","));
        assert_eq!(post(a, ok, &grande).await.0, 400);
        let justo = format!("[{}]", vec![ECO; MAX_BATCH].join(","));
        assert_eq!(post(a, ok, &justo).await.0, 200);
    }

    /// Sin `Content-Type: application/json` (un formulario de otro sitio), 415; cuerpo de más
    /// de MAX_BODY, 413.
    #[tokio::test]
    async fn tipo_y_tamano_del_cuerpo() {
        let a = server_con(usuarios()).await;
        let mut s = tokio::net::TcpStream::connect(a).await.unwrap();
        let req = format!(
            "POST / HTTP/1.1\r\nHost: x\r\nContent-Type: text/plain\r\nAuthorization: Bearer \
             secreto\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ECO}",
            ECO.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        assert!(out.starts_with("HTTP/1.1 415"), "{out}");
        let grande = format!("[\"{}\"]", "x".repeat(MAX_BODY));
        let (code, _) = post(a, Some("Bearer secreto"), &grande).await;
        assert_eq!(code, 413);
    }

    /// Más de MAX_CONCURRENT peticiones a la vez: 503 para las de más, sin bloquear.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn tope_de_peticiones_a_la_vez() {
        let a = server_con(usuarios()).await;
        let espera = r#"{"id":1,"method":"espera"}"#;
        let mut h = Vec::new();
        for _ in 0..MAX_CONCURRENT {
            h.push(tokio::spawn(async move {
                post(a, Some("Bearer secreto"), espera).await.0
            }));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(post(a, Some("Bearer secreto"), ECO).await.0, 503);
        for x in h {
            assert_eq!(x.await.unwrap(), 200);
        }
        assert_eq!(post(a, Some("Bearer secreto"), ECO).await.0, 200);
    }

    #[test]
    fn rpcauth_mal_escrito() {
        for (auth, wl) in [
            (vec!["sin-separador".to_string()], vec![]),
            (vec!["u:sal$00".to_string()], vec![]),
            (vec![format!("{COOKIE_USER}:s$00")], vec![]),
            (
                vec![rpcauth_line("u", "s", "p"), rpcauth_line("u", "t", "q")],
                vec![],
            ),
            (
                vec![rpcauth_line("u", "s", "p")],
                vec!["otro:eco".to_string()],
            ),
        ] {
            assert!(
                Auth::new("t".into(), &auth, &wl).is_err(),
                "{auth:?} {wl:?}"
            );
        }
        // Vector (calculado aparte con hmac y hashlib de Python): HMAC-SHA256(clave = "sal", "pass").
        assert_eq!(
            rpcauth_line("u", "sal", "pass"),
            format!(
                "u:sal${}",
                "60cca9c2cdeda1106a5238206e3b11bb3bbbd6cf8b4ef377f33a5655d85b238b"
            )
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
