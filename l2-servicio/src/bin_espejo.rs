//! `quantic-l2-espejo --config <archivo>`: espejo de los lotes de la L2. Copia y verifica cada
//! lote por su cuenta, y detecta a una fuente que miente. Solo regtest y solo loopback
//! (`docs/l2/servicio.md`, «Espejos»).
#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::Parser;
use quantic_l2_servicio::espejo::{ConfigEspejo, servir_espejo};

/// Espejo de los lotes de la L2. Solo regtest; solo escucha en loopback.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Configuración (TOML). Ver l2-servicio/espejo.regtest.toml.example.
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servir_espejo(ConfigEspejo::leer(&Args::parse().config)?).await
}
