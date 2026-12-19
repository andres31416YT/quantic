//! Cliente JSON-RPC de `quanticd`: URL y token por red (cookie en la carpeta de la red).
//!
//! El cliente solo habla HTTP, sin TLS. Un RPC que no está en esta máquina se rechaza salvo con
//! `permitir_remoto` (`--rpc-remoto-sin-cifrar`), y entonces con un aviso: el token y todas las
//! direcciones de la cartera viajarían en claro.
use std::{
    net::IpAddr,
    path::{Path, PathBuf},
};

use quantic_consensus::{ChainParams, Network};
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// Cómo se identifica el cliente ante el nodo.
enum Credencial {
    /// Token de la cookie: puede todo.
    Token(Zeroizing<String>),
    /// Usuario de `rpcauth`: puede lo que diga su `rpcwhitelist`.
    Usuario(String, Zeroizing<String>),
}

/// Cliente RPC.
pub struct Rpc {
    url: String,
    credencial: Credencial,
    http: reqwest::Client,
}

/// Comprueba la URL del RPC. Local: `http://` a 127.0.0.0/8, `::1` o `localhost`. Otra cosa
/// falla salvo con `permitir_remoto`; entonces devuelve el aviso para el usuario.
pub fn comprobar_url(url: &str, permitir_remoto: bool) -> anyhow::Result<Option<String>> {
    let u =
        reqwest::Url::parse(url).map_err(|e| anyhow::anyhow!("--rpc {url}: URL inválida ({e})"))?;
    if u.scheme() != "http" {
        anyhow::bail!(
            "--rpc {url}: este cliente solo habla http:// (no tiene TLS). Para un nodo en otra \
             máquina use un túnel cifrado, por ejemplo ssh -L 19734:127.0.0.1:19734 <servidor>"
        );
    }
    let host = u.host_str().unwrap_or("");
    // IPv6 viene entre corchetes. Una IPv4 dentro de IPv6 (`::ffff:127.0.0.1`) no cuenta como
    // local: solo las formas directas.
    let local = match host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        Ok(ip) => ip.is_loopback(),
        Err(_) => host.eq_ignore_ascii_case("localhost"),
    };
    if local {
        return Ok(None);
    }
    if !permitir_remoto {
        anyhow::bail!(
            "--rpc {url}: {host} no es esta máquina y el RPC va sin cifrar (HTTP): el token y \
             todas las direcciones de la cartera viajarían en claro. Use un túnel cifrado (ssh \
             -L) hacia 127.0.0.1 o, si acepta el riesgo, --rpc-remoto-sin-cifrar"
        );
    }
    Ok(Some(format!(
        "AVISO: el RPC {host} no es local y va SIN CIFRAR (HTTP): el token y todas las \
         direcciones de la cartera viajan en claro por la red"
    )))
}

/// `http://127.0.0.1:<puerto RPC de la red>`.
pub fn url_por_defecto(net: &ChainParams) -> String {
    format!("http://127.0.0.1:{}", net.rpc_port)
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
    /// Cliente con URL y token dados, sin comprobar la URL (para pruebas en 127.0.0.1; el
    /// binario usa [`Self::for_network`]).
    pub fn new(url: String, token: String) -> Self {
        Self {
            url,
            credencial: Credencial::Token(Zeroizing::new(token)),
            http: reqwest::Client::new(),
        }
    }

    /// Cliente con un usuario de `rpcauth`, para servicios que no deben tener la cookie. Solo
    /// una URL de esta máquina ([`comprobar_url`]), y sin pasar por el proxy del entorno.
    pub fn con_usuario(
        url: String,
        usuario: String,
        contrasena: Zeroizing<String>,
    ) -> anyhow::Result<Self> {
        comprobar_url(&url, false)?;
        Ok(Self {
            url,
            credencial: Credencial::Usuario(usuario, contrasena),
            http: reqwest::Client::builder().no_proxy().build()?,
        })
    }

    /// Cliente de la red `net`: `url` o `http://127.0.0.1:<puerto RPC de la red>`, y `token` o
    /// el de la cookie de la red en `datadir`. Una URL que no es local falla salvo con
    /// `permitir_remoto` ([`comprobar_url`]); entonces avisa por stderr.
    pub fn for_network(
        net: &ChainParams,
        url: Option<String>,
        token: Option<Zeroizing<String>>,
        datadir: &Path,
        permitir_remoto: bool,
    ) -> anyhow::Result<Self> {
        let url = url.unwrap_or_else(|| url_por_defecto(net));
        if let Some(aviso) = comprobar_url(&url, permitir_remoto)? {
            eprintln!("{aviso}");
        }
        let token = match token {
            Some(t) => t,
            None => {
                let path = cookie_path(&expand_home(datadir)?, net.network);
                let t = Zeroizing::new(std::fs::read_to_string(&path).map_err(|e| {
                    anyhow::anyhow!(
                        "no se pudo leer la cookie RPC {} ({e}): ¿está corriendo quanticd \
                         en {}? Pase --datadir, --network, --token-archivo o --pedir-token",
                        path.display(),
                        net.network.name()
                    )
                })?);
                Zeroizing::new(t.trim().to_string())
            }
        };
        Ok(Self {
            url,
            credencial: Credencial::Token(token),
            http: reqwest::Client::new(),
        })
    }

    /// Respuesta completa (`result` o `error`).
    pub async fn call_raw(&self, method: &str, params: Vec<Value>) -> anyhow::Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let peticion = self.http.post(&self.url);
        let peticion = match &self.credencial {
            Credencial::Token(t) => peticion.bearer_auth(t.as_str()),
            Credencial::Usuario(u, c) => peticion.basic_auth(u, Some(c.as_str())),
        };
        let http = peticion.json(&body).send().await?;
        if http.status() == reqwest::StatusCode::UNAUTHORIZED {
            match &self.credencial {
                Credencial::Token(_) => anyhow::bail!(
                    "token RPC rechazado: use la cookie del nodo (--datadir), --token-archivo o \
                     --pedir-token"
                ),
                Credencial::Usuario(u, _) => {
                    anyhow::bail!("el nodo rechazó la contraseña RPC del usuario {u}")
                }
            }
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

impl crate::cartera::Nodo for Rpc {
    async fn call(&self, method: &str, params: Vec<Value>) -> anyhow::Result<Value> {
        Rpc::call(self, method, params).await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rpc_local_o_remoto() {
        for u in [
            "http://127.0.0.1:29734",
            "http://127.9.9.9:1",
            "http://[::1]:19734",
            "http://localhost:9734",
            "http://LOCALHOST:9734/",
        ] {
            assert_eq!(comprobar_url(u, false).unwrap(), None, "{u}");
        }
        for u in [
            "http://192.168.1.10:19734",
            "http://10.0.0.1:19734",
            "http://0.0.0.0:19734",
            "http://nodo.example.com:19734",
            "http://[::ffff:127.0.0.1]:19734",
            "http://127.0.0.1.example.com:19734",
            "http://localhost.example.com:19734",
        ] {
            let e = comprobar_url(u, false).unwrap_err().to_string();
            assert!(
                e.contains("sin cifrar") && e.contains("--rpc-remoto-sin-cifrar"),
                "{u}: {e}"
            );
            let aviso = comprobar_url(u, true).unwrap().unwrap();
            assert!(aviso.contains("SIN CIFRAR"), "{u}: {aviso}");
        }
        // Sin TLS: https no sirve ni con el flag; una URL rota tampoco.
        for u in [
            "https://127.0.0.1:19734",
            "https://nodo.example.com",
            "no es una url",
        ] {
            assert!(comprobar_url(u, true).is_err(), "{u}");
        }
    }
}
