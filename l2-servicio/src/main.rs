//! `quantic-l2-servicio --config <archivo>`: servicio local de la L2 federada, solo regtest
//! (`docs/l2/servicio.md`).
#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::Parser;
use quantic_l2_servicio::{Config, servir};

/// Servicio local de la L2 federada. Solo regtest; su API solo escucha en loopback.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Configuración (TOML). Ver l2-servicio/servicio.regtest.toml.example.
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servir(Config::leer(&Args::parse().config)?).await
}
