//! Explorador de bloques de Quantic (`docs/explorador.md`): páginas HTML de solo lectura,
//! armadas en el servidor con lo que responde un `quanticd`. Sin JavaScript, sin recursos de otros
//! sitios; no guarda nada y no anota quién consultó qué.
//!
//! Habla con el nodo con un usuario de `rpcauth` propio que solo puede llamar a [`METODOS`]: si
//! puede más, no arranca. Como el faucet y la cartera web, por ahora no funciona en mainnet.
#![forbid(unsafe_code)]

pub mod datos;
pub mod html;
mod nodo;
mod paginas;

use std::{net::SocketAddr, path::Path, sync::Arc};

use anyhow::Context;
use axum::{Router, extract::DefaultBodyLimit, routing::get};
use quantic_consensus::Network;
use quantic_web::{Servidor, ServidorToml, Visitantes, cabeceras};
use serde::Deserialize;
use tokio::sync::Semaphore;

pub use nodo::METODOS;
pub use paginas::{
    BLOQUES_L2, MAX_BUSQUEDA, MAX_DIRECCION, MAX_FILAS, MAX_PREVIAS, POR_PAGINA, ULTIMOS,
};

/// Páginas que se arman a la vez; con todas ocupadas, 503 sin esperar.
const A_LA_VEZ: usize = 8;
/// Peticiones por minuto y por IP si la configuración no dice otra cosa.
const PETICIONES: u32 = 120;
/// Las peticiones son GET: no tienen cuerpo.
const MAX_CUERPO: usize = 1024;

/// Sin scripts (no hay `script-src`, así que `default-src 'none'` los prohíbe todos), sin
/// imágenes, sin marcos y sin nada de otros sitios. Solo la hoja de estilo propia y el buscador.
pub const CSP: &str = "default-src 'none'; style-src 'self'; form-action 'self'; base-uri 'none'; \
                       frame-ancestors 'none'";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toml {
    servidor: ServidorToml,
}

/// Configuración comprobada.
pub struct Config {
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
            servidor: t.servidor.comprobar("el explorador", PETICIONES)?,
        })
    }
}

/// Comprueba el nodo y los permisos de su usuario, y atiende hasta que se corte el proceso.
pub async fn servir(cfg: Config) -> anyhow::Result<()> {
    let rpc = cfg.servidor.rpc()?;
    cfg.servidor.comprobar_nodo(&rpc).await?;
    nodo::comprobar_permisos(&rpc).await?;
    let red = cfg.servidor.params.network;
    if red != Network::Mainnet {
        eprintln!("{}", quantic_wallet::AVISO_TESTNET);
    }
    let estado = Arc::new(paginas::Estado {
        nodo: nodo::Nodo::new(rpc),
        visitantes: Visitantes::new(&cfg.servidor),
        turnos: Semaphore::new(A_LA_VEZ),
        params: cfg.servidor.params.clone(),
    });
    let app = Router::new()
        .route("/", get(paginas::inicio))
        .route("/bloque/{hash}", get(paginas::bloque))
        .route("/altura/{n}", get(paginas::altura))
        .route("/tx/{txid}", get(paginas::tx))
        .route("/direccion/{direccion}", get(paginas::direccion))
        .route("/l2", get(paginas::l2))
        .route("/buscar", get(paginas::buscar))
        .route("/estilo.css", get(paginas::estilo))
        .fallback(paginas::otra)
        .layer(DefaultBodyLimit::max(MAX_CUERPO))
        .with_state(estado)
        .layer(axum::middleware::map_response(|r| async {
            cabeceras(r, CSP)
        }));
    let escucha = tokio::net::TcpListener::bind(cfg.servidor.escuchar).await?;
    eprintln!(
        "Explorador de {} en http://{}",
        red.name(),
        escucha.local_addr()?
    );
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
    fn el_ejemplo_es_valido_y_mainnet_no() {
        let t = include_str!("../explorador.testnet.toml.example");
        let c = Config::de_texto(t).unwrap();
        assert_eq!(c.servidor.params.network, Network::Testnet);
        assert!(c.servidor.escuchar.ip().is_loopback());
        assert_eq!(c.servidor.peticiones_por_minuto, 120);
        let e = Config::de_texto(&t.replace("red = \"testnet\"", "red = \"mainnet\""));
        let e = e.err().unwrap().to_string();
        assert!(e.contains("no funciona en mainnet"), "{e}");
        // El ejemplo trae la lista de métodos exacta.
        assert!(t.contains(&format!("explorador:{}\"]", METODOS.join(","))));
    }

    #[test]
    fn por_defecto_escucha_en_loopback() {
        let c = Config::de_texto(
            "[servidor]\nred = 'regtest'\nrpc_usuario = 'e'\nrpc_contrasena_archivo = 'c'\n",
        )
        .unwrap();
        assert_eq!(c.servidor.escuchar.to_string(), "127.0.0.1:8080");
        let e = Config::de_texto(
            "[servidor]\nred = 'regtest'\nescuchar = '0.0.0.0:8080'\nrpc_usuario = 'e'\n\
             rpc_contrasena_archivo = 'c'\n",
        );
        assert!(e.err().unwrap().to_string().contains("no cifra"));
    }

    #[test]
    fn la_csp_no_deja_scripts_ni_otros_sitios() {
        assert!(CSP.starts_with("default-src 'none';"));
        for prohibido in ["script-src", "unsafe", "http", "*", "data:"] {
            assert!(!CSP.contains(prohibido), "{prohibido}");
        }
    }
}
