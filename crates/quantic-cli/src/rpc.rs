//! Cliente JSON-RPC de `quanticd`: URL y token por red (cookie en la carpeta de la red).
use std::path::{Path, PathBuf};

use quantic_consensus::{ChainParams, Network};
use serde_json::{Value, json};

/// Cliente RPC.
pub struct Rpc {
    url: String,
    token: String,
    http: reqwest::Client,
}

/// Expande un `~` inicial con la carpeta del usuario (como `quanticd`).
pub fn expand_home(path: &Path) -> anyhow::Result<PathBuf> {
    let Ok(rest) = path.strip_prefix("~") else {
        return Ok(path.to_path_buf());
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow::anyhow!("--datadir usa `~` pero no hay HOME definido"))?;
    Ok(PathBuf::from(home).join(rest))
}

/// `<datadir>/<red>/.cookie` (mainnet: `<datadir>/.cookie`), igual que la escribe `quanticd`.
pub fn cookie_path(datadir: &Path, n: Network) -> PathBuf {
    let dir = match n.data_subdir() {
        Some(sub) => datadir.join(sub),
        None => datadir.to_path_buf(),
    };
    dir.join(".cookie")
}

impl Rpc {
    /// Cliente con URL y token dados.
    pub fn new(url: String, token: String) -> Self {
        Self {
            url,
            token,
            http: reqwest::Client::new(),
        }
    }

    /// Cliente de la red `net`: `url` o `http://127.0.0.1:<puerto RPC de la red>`, y `token` o
    /// el de la cookie de la red en `datadir`.
    pub fn for_network(
        net: &ChainParams,
        url: Option<String>,
        token: Option<String>,
        datadir: &Path,
    ) -> anyhow::Result<Self> {
        let url = url.unwrap_or_else(|| format!("http://127.0.0.1:{}", net.rpc_port));
        let token = match token {
            Some(t) => t,
            None => {
                let path = cookie_path(&expand_home(datadir)?, net.network);
                std::fs::read_to_string(&path)
                    .map_err(|e| {
                        anyhow::anyhow!(
                            "no se pudo leer la cookie RPC {} ({e}): ¿está corriendo quanticd \
                             en {}? Pase --token, --datadir o --network",
                            path.display(),
                            net.network.name()
                        )
                    })?
                    .trim()
                    .to_string()
            }
        };
        Ok(Self::new(url, token))
    }

    /// Respuesta completa (`result` o `error`).
    pub async fn call_raw(&self, method: &str, params: Vec<Value>) -> anyhow::Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let http = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await?;
        if http.status() == reqwest::StatusCode::UNAUTHORIZED {
            anyhow::bail!(
                "token RPC rechazado: pase --token o QUANTIC_RPC_TOKEN con el contenido de <datadir>/.cookie"
            );
        }
        Ok(http.error_for_status()?.json().await?)
    }

    /// Solo `result`; un `error` del nodo se devuelve como error.
    pub async fn call(&self, method: &str, params: Vec<Value>) -> anyhow::Result<Value> {
        let mut r = self.call_raw(method, params).await?;
        if let Some(e) = r.get("error").filter(|e| !e.is_null()) {
            let msg = e.get("message").and_then(Value::as_str).unwrap_or("");
            anyhow::bail!(
                "{method}: {}",
                if msg.is_empty() {
                    e.to_string()
                } else {
                    msg.to_string()
                }
            );
        }
        Ok(r["result"].take())
    }
}
