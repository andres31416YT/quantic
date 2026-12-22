//! `quantic-explorador --config <archivo>`: explorador de bloques web de solo lectura
//! (`docs/explorador.md`).
#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::Parser;
use quantic_explorador::{Config, servir};

/// Explorador de bloques de testnet y regtest, de solo lectura. No funciona en mainnet.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Configuración (TOML). Ver explorador/explorador.testnet.toml.example.
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servir(Config::leer(&Args::parse().config)?).await
}
