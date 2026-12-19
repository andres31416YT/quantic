//! `quantic-cartera-web --config <archivo>`: servidor de la cartera web (`docs/cartera-web.md`).
#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::Parser;
use quantic_cartera_web::{Config, servir};

/// Sirve la cartera web de testnet y regtest. No funciona en mainnet.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Configuración (TOML). Ver cartera-web/servidor/cartera-web.testnet.toml.example.
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servir(Config::leer(&Args::parse().config)?).await
}
