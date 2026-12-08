//! Configuración (`quantic.toml`). Todo valor tiene un predeterminado seguro.
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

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
    /// Nodos semilla adicionales (`ip`, `ip:puerto` o `host[:puerto]`).
    pub seeds: Vec<String>,
    /// Conectar **solo** a estas direcciones (pruebas): sin libreta ni semillas.
    pub connect: Vec<String>,
    /// Conexiones manuales permanentes; no cuentan en el límite de salientes.
    pub addnode: Vec<String>,
    /// Consultar las semillas DNS de la red (con DNSSEC) si no hay pares.
    pub dnsseed: bool,
    /// Usar la lista fija de respaldo si las semillas DNS no alcanzan.
    pub fixedseeds: bool,
    /// Poda: conservar solo los últimos N MB de bloques (0 = nodo archivo).
    pub prune_mb: u64,
    /// Tope de la mempool en MB.
    pub mempool_mb: usize,
    /// Dirección que cobra los bloques de `getauxblock` sin dirección (minería fusionada).
    pub mining_address: Option<String>,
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
            connect: Vec::new(),
            addnode: Vec::new(),
            dnsseed: true,
            fixedseeds: true,
            prune_mb: 0,
            mempool_mb: 300,
            mining_address: None,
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
        c.datadir = expand_home(&c.datadir)?;
        c.outbound = c.outbound.max(quantic_p2p::MIN_OUTBOUND);
        // Poda mínima: 2 días de bloques de 8 MB, para poder deshacer reorganizaciones.
        if c.prune_mb != 0 {
            c.prune_mb = c.prune_mb.max(11_520);
        }
        Ok(c)
    }
}

/// Un nodo que ya podó no tiene los bloques viejos: no puede arrancar como archivo
/// (`prune_mb = 0`), porque se anunciaría con `NODE_NETWORK` sin poder servirlos.
pub fn check_prune_mode(prune_mb: u64, prune_height: u64) -> anyhow::Result<()> {
    if prune_mb == 0 && prune_height > 0 {
        anyhow::bail!(
            "la cadena está podada hasta la altura {prune_height}: no se puede arrancar como nodo \
             archivo (prune_mb = 0). Pon prune_mb ≥ 11520 o sincroniza desde cero con un \
             directorio de datos vacío"
        );
    }
    Ok(())
}

/// Expande un `~` inicial con la carpeta del usuario. El sistema no lo hace por
/// nosotros: sin esto, `~/.quantic` crearía una carpeta llamada `~` en el directorio actual.
fn expand_home(path: &Path) -> anyhow::Result<PathBuf> {
    let Ok(rest) = path.strip_prefix("~") else {
        return Ok(path.to_path_buf());
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("datadir usa `~` pero no hay HOME definido; use una ruta absoluta")
        })?;
    Ok(PathBuf::from(home).join(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn podado_no_arranca_como_archivo() {
        assert!(check_prune_mode(0, 0).is_ok(), "archivo sin podar");
        assert!(check_prune_mode(11_520, 0).is_ok(), "podado nuevo");
        assert!(check_prune_mode(11_520, 500).is_ok(), "sigue podado");
        let e = check_prune_mode(0, 500).unwrap_err().to_string();
        assert!(e.contains("500") && e.contains("prune_mb"), "{e}");
    }

    #[test]
    fn rutas_sin_tilde_no_cambian() {
        let p = PathBuf::from("/var/lib/quantic");
        assert_eq!(expand_home(&p).ok(), Some(p));
        let r = PathBuf::from("datos/~x");
        assert_eq!(expand_home(&r).ok(), Some(r));
    }

    #[test]
    fn tilde_se_expande_a_la_carpeta_del_usuario() {
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        else {
            return;
        };
        let got = expand_home(Path::new("~/.quantic")).ok();
        assert_eq!(got, Some(PathBuf::from(home).join(".quantic")));
        assert!(!got.is_some_and(|p| p.starts_with("~")));
    }
}
