//! quantic-cli — llama al RPC de quanticd y opera la cartera local.
use clap::{Parser, Subcommand};
use quantic_crypto::slhdsa;
use quantic_wallet::{Wallet, address, builder::commitment};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "quantic-cli", version, about = "Cliente de Quantic")]
struct Cli {
    /// URL del RPC.
    #[arg(long, default_value = "http://127.0.0.1:9734")]
    rpc: String,
    /// Token (contenido de <datadir>/.cookie).
    #[arg(long, env = "QUANTIC_RPC_TOKEN", default_value = "")]
    token: String,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Llama un método RPC con parámetros JSON. `@archivo` pasa el contenido del archivo como
    /// texto (para datos grandes, como un checkpoint firmado de ~480 KB en hex).
    Rpc { method: String, params: Vec<String> },
    /// Crea una cartera nueva y muestra la frase de 24 palabras (anótela en papel).
    NewWallet,
    /// Muestra la dirección `index` de una frase (lee la frase de QUANTIC_MNEMONIC).
    Address {
        #[arg(long, default_value_t = 0)]
        index: u32,
        #[arg(long, default_value = "qt")]
        hrp: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Rpc { method, params } => {
            let params: Vec<Value> = params
                .iter()
                .map(|p| match p.strip_prefix('@') {
                    Some(f) => std::fs::read_to_string(f)
                        .map(|t| json!(t.trim()))
                        .map_err(|e| anyhow::anyhow!("no se pudo leer {f}: {e}")),
                    None => Ok(serde_json::from_str(p).unwrap_or(json!(p))),
                })
                .collect::<anyhow::Result<_>>()?;
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
            let http = reqwest::Client::new()
                .post(&cli.rpc)
                .bearer_auth(&cli.token)
                .json(&body)
                .send()
                .await?;
            if http.status() == reqwest::StatusCode::UNAUTHORIZED {
                anyhow::bail!(
                    "token RPC rechazado: pase --token o QUANTIC_RPC_TOKEN con el contenido de <datadir>/.cookie"
                );
            }
            let http = http.error_for_status()?;
            let resp: Value = http.json().await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Cmd::NewWallet => {
            let (_, phrase) = Wallet::generate()?;
            println!("{phrase}");
        }
        Cmd::Address { index, hrp } => {
            let phrase = std::env::var("QUANTIC_MNEMONIC")?;
            let w = Wallet::from_mnemonic(&phrase, "")?;
            // Hoja de recuperación estándar (S6).
            let k = w.keys(0, index, slhdsa::Params::Sha2_256s)?;
            let a = address::encode(&hrp, &commitment(&k))
                .ok_or_else(|| anyhow::anyhow!("hrp inválido"))?;
            println!("{a}");
        }
    }
    Ok(())
}
