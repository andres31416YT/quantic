//! Configuración (TOML).
use std::{net::SocketAddr, path::PathBuf};

use hickory_proto::rr::Name;
use quantic_consensus::ChainParams;
use serde::Deserialize;

use crate::zone::ZoneInfo;

/// Archivo de configuración. Ver `docs/seeder.md`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// `mainnet`, `testnet` o `regtest`.
    pub network: String,
    /// Zona que sirve (p. ej. `seed.quantic.example.`).
    pub zone: String,
    /// Nombre del servidor autoritativo (registro NS).
    pub ns: String,
    /// Buzón del responsable en formato SOA (`hostmaster.quantic.example.`).
    pub mbox: String,
    /// Dónde escucha el DNS (UDP y TCP). Por defecto un puerto sin privilegios; el 53 se
    /// redirige afuera (Docker, nftables).
    #[serde(default = "default_dns_listen")]
    pub dns_listen: SocketAddr,
    /// Directorio de datos (llave de la zona y nodos conocidos).
    pub datadir: PathBuf,
    /// Nodos iniciales para rastrear (`ip:puerto`).
    #[serde(default)]
    pub seeds: Vec<SocketAddr>,
    /// Sondeos simultáneos.
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    /// Cada cuánto se rearma y refirma la zona.
    #[serde(default = "default_refresh")]
    pub refresh_secs: u64,
}

fn default_dns_listen() -> SocketAddr {
    SocketAddr::from(([0, 0, 0, 0], 5353))
}
fn default_concurrency() -> usize {
    64
}
fn default_refresh() -> u64 {
    30
}

impl Config {
    /// Lee y valida.
    pub fn parse(text: &str) -> Result<Self, String> {
        let c: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        c.params()?;
        c.zone_info()?;
        if !(1..=1024).contains(&c.concurrency) {
            return Err("concurrency debe estar entre 1 y 1024".into());
        }
        if !(10..=3600).contains(&c.refresh_secs) {
            return Err("refresh_secs debe estar entre 10 y 3600".into());
        }
        Ok(c)
    }

    /// Parámetros de la red.
    pub fn params(&self) -> Result<ChainParams, String> {
        match self.network.as_str() {
            "mainnet" => Ok(ChainParams::mainnet()),
            "testnet" => Ok(ChainParams::testnet()),
            "regtest" => Ok(ChainParams::regtest()),
            o => Err(format!("red desconocida: {o}")),
        }
    }

    /// Nombres de la zona (deben ser absolutos, con punto final).
    pub fn zone_info(&self) -> Result<ZoneInfo, String> {
        let fqdn = |s: &str, what: &str| -> Result<Name, String> {
            let n = Name::from_ascii(s).map_err(|e| format!("{what}: {e}"))?;
            if n.is_fqdn() {
                Ok(n)
            } else {
                Err(format!("{what} debe terminar en punto: {s}"))
            }
        };
        Ok(ZoneInfo {
            origin: fqdn(&self.zone, "zone")?,
            ns: fqdn(&self.ns, "ns")?,
            mbox: fqdn(&self.mbox, "mbox")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"
network = "testnet"
zone = "seed.testnet.quantic.example."
ns = "ns1.quantic.example."
mbox = "hostmaster.quantic.example."
datadir = "/var/lib/quantic-seeder"
"#;

    #[test]
    fn valores_por_defecto_y_validacion() {
        let c = Config::parse(OK).unwrap();
        assert_eq!(c.dns_listen.port(), 5353);
        assert_eq!(c.refresh_secs, 30);
        assert!(Config::parse(&OK.replace("testnet\"", "otra\"")).is_err());
        assert!(Config::parse(&OK.replace("example.\"\nns", "example\"\nns")).is_err());
        assert!(Config::parse(&format!("{OK}concurrency = 0\n")).is_err());
        assert!(Config::parse(&format!("{OK}desconocida = 1\n")).is_err());
    }
}
