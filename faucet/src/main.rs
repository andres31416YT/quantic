//! `quantic-faucet --config <archivo>`: faucet web de testnet y regtest (`docs/faucet.md`).
#![forbid(unsafe_code)]

use std::path::PathBuf;

use clap::Parser;
use quantic_faucet::{config::Config, web};

/// Reparte monedas de testnet, que no tienen valor. No funciona en mainnet.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Configuración (TOML). Ver faucet/faucet.testnet.toml.example.
    #[arg(long)]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    web::servir(Config::leer(&Args::parse().config)?).await
}
