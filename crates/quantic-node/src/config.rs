//! Configuración (`quantic.toml`). Todo valor tiene un predeterminado seguro.
use std::{net::SocketAddr, path::PathBuf};

use serde::Deserialize;

/// Configuración del nodo.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// "mainnet" | "testnet" | "regtest".
    pub network: String,
    /// Carpeta de datos.
    pub datadir: PathBuf,
    /// Dirección P2P de escucha.
    pub listen: SocketAddr,
    /// Dirección RPC (solo localhost por defecto).
    pub rpc_listen: SocketAddr,
    /// Conexiones salientes (mínimo 10, no se puede bajar).
    pub outbound: usize,
    /// Nodos semilla adicionales.
    pub seeds: Vec<String>,
    /// Poda: conservar solo los últimos N MB de bloques (0 = nodo archivo).
    pub prune_mb: u64,
    /// Tope de la mempool en MB.
    pub mempool_mb: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            network: "mainnet".into(),
            datadir: PathBuf::from("~/.quantic"),
            listen: "0.0.0.0:9733"
                .parse()
                .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 9733))),
            rpc_listen: SocketAddr::from(([127, 0, 0, 1], 9734)),
            outbound: quantic_p2p::MIN_OUTBOUND,
            seeds: Vec::new(),
            prune_mb: 0,
            mempool_mb: 300,
        }
    }
}

impl Config {
    /// Carga y aplica mínimos de seguridad.
    pub fn load(path: Option<&std::path::Path>) -> anyhow::Result<Self> {
        let mut c: Config = match path {
            Some(p) => toml::from_str(&std::fs::read_to_string(p)?)?,
            None => Config::default(),
        };
        c.outbound = c.outbound.max(quantic_p2p::MIN_OUTBOUND);
        // Poda mínima: 2 días de bloques de 8 MB, para poder deshacer reorganizaciones.
        if c.prune_mb != 0 {
            c.prune_mb = c.prune_mb.max(11_520);
        }
        Ok(c)
    }
}
