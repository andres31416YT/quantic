//! Acceso al nodo: solo los métodos de consulta de [`METODOS`], cada uno con su plazo.
use std::time::Duration;

use anyhow::bail;
use quantic_cli::rpc::Rpc;
use serde_json::{Value, json};

/// Métodos del RPC que usa el explorador: los de su `rpcwhitelist`. Todos son de consulta.
pub const METODOS: [&str; 9] = [
    "getblockchaininfo",
    "getmempoolinfo",
    "getindexinfo",
    "getblockhash",
    "getblockheader",
    "getblock",
    "getrawtransaction",
    "getaddressbalance",
    "getaddresstxids",
];

/// Plazo de cada consulta.
const PLAZO: Duration = Duration::from_secs(10);

/// Por qué una consulta no dio resultado.
#[derive(Debug)]
pub enum Fallo {
    /// El nodo no contesta, no a tiempo o no con algo que se entienda.
    SinNodo,
    /// El nodo contestó con un error (bloque desconocido, altura fuera de la cadena…). El texto
    /// es del nodo: se usa para decidir qué decir, no se muestra tal cual.
    Rechazo(String),
    /// El método no está en [`METODOS`]: no se pidió.
    NoPermitido,
}

/// El nodo, con el usuario del explorador.
pub struct Nodo {
    rpc: Rpc,
}

impl Nodo {
    /// Con el cliente `rpc` (usuario de `rpcauth`, nunca la cookie).
    pub fn new(rpc: Rpc) -> Self {
        Self { rpc }
    }

    /// Llama a `metodo`, que tiene que estar en [`METODOS`]: otro no sale de aquí.
    pub async fn llamar(&self, metodo: &str, params: Vec<Value>) -> Result<Value, Fallo> {
        if !METODOS.contains(&metodo) {
            eprintln!("método fuera de la lista del explorador, no se pide: {metodo}");
            return Err(Fallo::NoPermitido);
        }
        match tokio::time::timeout(PLAZO, self.rpc.call_raw(metodo, params)).await {
            Ok(Ok(mut v)) => match v.get("error").filter(|e| !e.is_null()) {
                Some(e) => Err(Fallo::Rechazo(
                    e["message"].as_str().unwrap_or_default().to_string(),
                )),
                None => Ok(v["result"].take()),
            },
            // Ni los parámetros ni la contraseña van al registro: solo qué falló.
            Ok(Err(e)) => {
                eprintln!("el nodo no respondió a {metodo}: {e:#}");
                Err(Fallo::SinNodo)
            }
            Err(_) => {
                eprintln!("el nodo no contestó a tiempo a {metodo}");
                Err(Fallo::SinNodo)
            }
        }
    }
}

/// ¿El nodo cortó la petición con HTTP 403 (método fuera de la `rpcwhitelist` del usuario)?
fn es_403(e: &anyhow::Error) -> bool {
    e.downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .is_some_and(|s| s == reqwest::StatusCode::FORBIDDEN)
}

/// Al arrancar: el usuario puede llamar a cada método de [`METODOS`] y a ningún otro. Si puede
/// más, es que el nodo no tiene una `rpcwhitelist` para él, y el explorador no arranca.
pub async fn comprobar_permisos(rpc: &Rpc) -> anyhow::Result<()> {
    let info = rpc.call("getblockchaininfo", vec![]).await?;
    let punta = info["bestblockhash"]
        .as_str()
        .map_or_else(|| "00".repeat(48), str::to_string);
    let nada = "00".repeat(48);
    for (m, p) in [
        ("getmempoolinfo", json!([])),
        ("getindexinfo", json!([])),
        ("getblockhash", json!([0])),
        ("getblockheader", json!([punta])),
        ("getblock", json!([punta, 1])),
        // Un txid que no existe: el nodo contesta con un error, no con 403.
        ("getrawtransaction", json!([nada])),
        // Una lista vacía: el nodo contesta con un error (o que falta addrindex), no con 403.
        ("getaddressbalance", json!([[]])),
        ("getaddresstxids", json!([[]])),
    ] {
        let params = p.as_array().cloned().unwrap_or_default();
        if let Err(e) = rpc.call_raw(m, params).await {
            if es_403(&e) {
                bail!(
                    "el usuario RPC del explorador no puede llamar a {m}: agréguelo a su rpcwhitelist"
                );
            }
            return Err(e);
        }
    }
    // Un método de consulta que el explorador no usa: tiene que dar 403.
    match rpc.call_raw("getconnectioncount", vec![]).await {
        Err(e) if es_403(&e) => Ok(()),
        Err(e) => Err(e),
        Ok(_) => bail!(
            "el usuario RPC del explorador puede llamar a métodos que no necesita: póngale en el \
             nodo rpcwhitelist = [\"<usuario>:{}\"]",
            METODOS.join(",")
        ),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn la_lista_solo_tiene_consultas() {
        for m in METODOS {
            assert!(m.starts_with("get"), "{m}");
        }
        for m in [
            "sendrawtransaction",
            "generatetoaddress",
            "submitauxblock",
            "pruneblockchain",
            "importaddresses",
            "setban",
            "addnode",
            "stop",
        ] {
            assert!(!METODOS.contains(&m), "{m}");
        }
    }

    #[tokio::test]
    async fn un_metodo_fuera_de_la_lista_no_se_pide() {
        // Un puerto donde nadie escucha: si se pidiera, el error sería de conexión (SinNodo).
        let n = Nodo::new(Rpc::new("http://127.0.0.1:9".into(), "x".into()));
        let r = n.llamar("sendrawtransaction", vec![json!("00")]).await;
        assert!(matches!(r, Err(Fallo::NoPermitido)), "{r:?}");
        let r = n.llamar("stop", vec![]).await;
        assert!(matches!(r, Err(Fallo::NoPermitido)), "{r:?}");
        let r = n.llamar("getblockchaininfo", vec![]).await;
        assert!(matches!(r, Err(Fallo::SinNodo)), "{r:?}");
    }
}
