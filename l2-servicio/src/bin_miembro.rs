//! `quantic-l2-miembro --config <archivo>`: un miembro de la federación de la L2, con una sola
//! llave de PRUEBA y su propia conexión al nodo. Solo regtest y solo loopback
//! (`docs/l2/servicio.md`, «Miembros separados»).
#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::Parser;
use quantic_l2_servicio::miembro::{ConfigMiembro, servir_miembro};

/// Miembro de la federación de la L2. Solo regtest; solo escucha en loopback.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Configuración (TOML). Ver l2-servicio/miembro.regtest.toml.example.
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servir_miembro(ConfigMiembro::leer(&Args::parse().config)?).await
}
