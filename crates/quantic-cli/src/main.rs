//! quantic-cli — llama al RPC de quanticd y opera la cartera local.
use clap::{Parser, Subcommand};
use quantic_consensus::ChainParams;
use quantic_wallet::{Wallet, WalletPath, address, builder::commitment};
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
    /// Ruta `m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/…/"0"/índice` (SLIP-0027, `docs/cartera.md`);
    /// la moneda sale de la red del `hrp` (9733 en mainnet, 1 en testnet y regtest). La ruta se
    /// imprime en stderr y la dirección en stdout.
    Address {
        #[arg(long, default_value_t = 0)]
        index: u32,
        #[arg(long, default_value_t = 0)]
        account: u32,
        #[arg(long, default_value = "qt")]
        hrp: String,
    },
}

/// Parámetros de `rpc`: cada uno se lee como JSON (números, `true`, listas…) y, si no es JSON
/// válido, como texto. `@archivo` pasa el contenido del archivo como texto, sin espacios ni
/// saltos de línea a los costados.
fn parse_params(params: &[String]) -> anyhow::Result<Vec<Value>> {
    params
        .iter()
        .map(|p| match p.strip_prefix('@') {
            Some(f) => std::fs::read_to_string(f)
                .map(|t| json!(t.trim()))
                .map_err(|e| anyhow::anyhow!("no se pudo leer {f}: {e}")),
            None => Ok(serde_json::from_str(p).unwrap_or(json!(p))),
        })
        .collect()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Rpc { method, params } => {
            let params = parse_params(&params)?;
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
        Cmd::Address {
            index,
            account,
            hrp,
        } => {
            let params = [
                ChainParams::mainnet(),
                ChainParams::testnet(),
                ChainParams::regtest(),
            ]
            .into_iter()
            .find(|p| p.hrp == hrp)
            .ok_or_else(|| anyhow::anyhow!("hrp desconocido: use qt, tqt o rqt"))?;
            let phrase = std::env::var("QUANTIC_MNEMONIC")?;
            let w = Wallet::from_mnemonic(&phrase, "")?;
            let path = WalletPath::receive(params.bip44_coin_type, account, index)?;
            // Hoja de recuperación estándar de la red (S6).
            let k = w.keys(&path, params.recovery_params)?;
            let a = address::encode(&hrp, &commitment(&k))
                .ok_or_else(|| anyhow::anyhow!("hrp inválido"))?;
            // La ruta va a stderr: stdout queda solo con la dirección, para los scripts.
            eprintln!("{path}");
            println!("{a}");
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> anyhow::Result<Vec<Value>> {
        parse_params(&v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn json_si_se_puede_y_si_no_texto() {
        assert_eq!(
            p(&["5", "true", "\"x\"", "[1,2]", "abc", "qt1q…", "1e3"]).unwrap(),
            vec![
                json!(5),
                json!(true),
                json!("x"),
                json!([1, 2]),
                json!("abc"),
                json!("qt1q…"),
                json!(1000.0)
            ]
        );
        // Un id de bloque en hex que empieza con dígitos no se vuelve número.
        let id = "00ab".repeat(24);
        assert_eq!(p(&[&id]).unwrap(), vec![json!(id)]);
        assert!(p(&[]).unwrap().is_empty());
    }

    #[test]
    fn arroba_lee_el_archivo_sin_espacios_a_los_costados() {
        let f = std::env::temp_dir().join(format!("quantic-cli-{}.hex", std::process::id()));
        std::fs::write(&f, "  abcdef\n\n").unwrap();
        let arg = format!("@{}", f.display());
        assert_eq!(p(&[&arg, "1"]).unwrap(), vec![json!("abcdef"), json!(1)]);
        let _ = std::fs::remove_file(&f);
        let e = p(&[&arg]).unwrap_err().to_string();
        assert!(e.contains("no se pudo leer"), "{e}");
    }
}
