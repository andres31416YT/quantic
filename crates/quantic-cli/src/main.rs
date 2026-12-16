//! quantic-cli — llama al RPC de quanticd y opera la cartera local.
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use quantic_consensus::{ChainParams, Network};
use quantic_wallet::{Wallet, WalletPath, address, builder::commitment};
use serde_json::{Value, json};

#[derive(Parser)]
#[command(name = "quantic-cli", version, about = "Cliente de Quantic")]
struct Cli {
    /// Red: mainnet, testnet o regtest. Fija el puerto RPC, la carpeta de la cookie y el HRP
    /// de `address`. Si falta: la del `--hrp` de `address`, o mainnet.
    #[arg(long)]
    network: Option<String>,
    /// URL del RPC. Si falta: `http://127.0.0.1:<puerto RPC de la red>` (9734 / 19734 / 29734).
    #[arg(long)]
    rpc: Option<String>,
    /// Token RPC. Si falta: se lee de `<datadir>/<red>/.cookie`.
    #[arg(long, env = "QUANTIC_RPC_TOKEN")]
    token: Option<String>,
    /// Carpeta de datos base del nodo (la misma `datadir` de su TOML).
    #[arg(long, default_value = "~/.quantic")]
    datadir: PathBuf,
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
    /// la moneda sale de la red (`--network` o `--hrp`: 9733 en mainnet, 1 en testnet y regtest). La ruta se
    /// imprime en stderr y la dirección en stdout.
    Address {
        #[arg(long, default_value_t = 0)]
        index: u32,
        #[arg(long, default_value_t = 0)]
        account: u32,
        /// HRP: qt, tqt o rqt. Si falta, el de `--network`. Si no coincide con `--network`, falla.
        #[arg(long)]
        hrp: Option<String>,
    },
}

/// Red pedida: `--network`, o la del `--hrp` (para que `address --hrp rqt` siga sirviendo sola),
/// o mainnet. Si las dos están y no coinciden, falla.
fn pick_network(network: Option<&str>, hrp: Option<&str>) -> anyhow::Result<ChainParams> {
    let by_name = match network {
        Some(n) => Some(ChainParams::from_name(n).ok_or_else(|| {
            anyhow::anyhow!("red desconocida: {n} (use mainnet, testnet o regtest)")
        })?),
        None => None,
    };
    let by_hrp = match hrp {
        Some(h) => Some(
            Network::ALL
                .into_iter()
                .map(ChainParams::for_network)
                .find(|p| p.hrp == h)
                .ok_or_else(|| anyhow::anyhow!("hrp desconocido: {h} (use qt, tqt o rqt)"))?,
        ),
        None => None,
    };
    match (by_name, by_hrp) {
        (Some(a), Some(b)) if a.network != b.network => anyhow::bail!(
            "--hrp {} es de {}, pero --network es {}",
            b.hrp,
            b.network.name(),
            a.network.name()
        ),
        (Some(p), _) | (None, Some(p)) => Ok(p),
        (None, None) => Ok(ChainParams::mainnet()),
    }
}

/// Expande un `~` inicial con la carpeta del usuario (como `quanticd`).
fn expand_home(path: &Path) -> anyhow::Result<PathBuf> {
    let Ok(rest) = path.strip_prefix("~") else {
        return Ok(path.to_path_buf());
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow::anyhow!("--datadir usa `~` pero no hay HOME definido"))?;
    Ok(PathBuf::from(home).join(rest))
}

/// `<datadir>/<red>/.cookie` (mainnet: `<datadir>/.cookie`), igual que la escribe `quanticd`.
fn cookie_path(datadir: &Path, n: Network) -> PathBuf {
    let dir = match n.data_subdir() {
        Some(sub) => datadir.join(sub),
        None => datadir.to_path_buf(),
    };
    dir.join(".cookie")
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
            let net = pick_network(cli.network.as_deref(), None)?;
            let url = cli
                .rpc
                .unwrap_or_else(|| format!("http://127.0.0.1:{}", net.rpc_port));
            let token = match cli.token {
                Some(t) => t,
                None => {
                    let path = cookie_path(&expand_home(&cli.datadir)?, net.network);
                    std::fs::read_to_string(&path)
                        .map_err(|e| {
                            anyhow::anyhow!(
                                "no se pudo leer la cookie RPC {} ({e}): ¿está corriendo quanticd \
                                 en {}? Pase --token, --datadir o --network",
                                path.display(),
                                net.network.name()
                            )
                        })?
                        .trim()
                        .to_string()
                }
            };
            let params = parse_params(&params)?;
            let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
            let http = reqwest::Client::new()
                .post(&url)
                .bearer_auth(&token)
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
            let params = pick_network(cli.network.as_deref(), hrp.as_deref())?;
            let hrp = params.hrp;
            let phrase = std::env::var("QUANTIC_MNEMONIC")?;
            let w = Wallet::from_mnemonic(&phrase, "")?;
            let path = WalletPath::receive(params.bip44_coin_type, account, index)?;
            // Hoja de recuperación estándar de la red (S6).
            let k = w.keys(&path, params.recovery_params)?;
            let a = address::encode(hrp, &commitment(&k))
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
    fn red_por_nombre_o_por_hrp() {
        let n = |net: Option<&str>, hrp: Option<&str>| pick_network(net, hrp).map(|p| p.network);
        assert_eq!(n(None, None).unwrap(), Network::Mainnet);
        assert_eq!(n(Some("testnet"), None).unwrap(), Network::Testnet);
        assert_eq!(n(None, Some("rqt")).unwrap(), Network::Regtest);
        assert_eq!(n(Some("regtest"), Some("rqt")).unwrap(), Network::Regtest);
        let e = n(Some("testnet"), Some("qt")).unwrap_err().to_string();
        assert!(e.contains("--hrp qt") && e.contains("testnet"), "{e}");
        assert!(n(Some("signet"), None).is_err());
        assert!(n(None, Some("bc")).is_err());
    }

    #[test]
    fn cookie_en_la_carpeta_de_la_red() {
        let d = Path::new("/d");
        assert_eq!(
            cookie_path(d, Network::Mainnet),
            PathBuf::from("/d/.cookie")
        );
        assert_eq!(
            cookie_path(d, Network::Testnet),
            PathBuf::from("/d/testnet/.cookie")
        );
        assert_eq!(
            cookie_path(d, Network::Regtest),
            PathBuf::from("/d/regtest/.cookie")
        );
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
