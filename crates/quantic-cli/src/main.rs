//! quantic-cli — llama al RPC de quanticd y opera la cartera local.
use std::{io::BufRead, path::PathBuf};

use clap::{Parser, Subcommand};
use quantic_cli::{
    cartera::{self, Cartera, Envio},
    monto::{format_qtic, format_signed, parse_qtic},
    rpc::Rpc,
    secreto::{self, FuenteContrasena, FuenteFrase},
};
use quantic_consensus::{ChainParams, Network};
use quantic_wallet::{Wallet, WalletPath, address, builder::commitment};
use serde_json::{Value, json};
use zeroize::Zeroizing;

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
    /// Muestra la dirección `index` de una frase (pedida sin eco, o de `--frase-archivo`).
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
        #[command(flatten)]
        s: FraseArgs,
    },
    /// Saldo de la cartera: confirmado (gastable), inmaduro (coinbase de
    /// menos de 100 bloques) y sin confirmar (neto de la mempool).
    Saldo {
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Monedas de la cartera, confirmadas y en la mempool.
    ListarUtxo {
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Transacciones que pagan a la cartera o gastan sus monedas.
    Historial {
        #[command(flatten)]
        c: CarteraArgs,
    },
    /// Envía `monto` QTIC (hasta 8 decimales) a una dirección de la red. Muestra el resumen y
    /// pide confirmación («si») antes de enviar.
    Enviar {
        destino: String,
        monto: String,
        /// Tarifa total en quanta por vbyte (base + propina). Si falta: la de `estimatefee 6`
        /// o, sin datos, la mínima. Nunca menos que la mínima.
        #[arg(long)]
        tarifa: Option<u64>,
        #[command(flatten)]
        c: CarteraArgs,
    },
}

/// De dónde salen la frase y la contraseña BIP-39. Por defecto, la frase se pide sin eco en la
/// terminal y no hay contraseña.
#[derive(clap::Args)]
struct FraseArgs {
    /// Lee la frase de este archivo (solo Unix). Tiene que ser suyo y con permisos 0600 (o
    /// 0400); si no, se niega.
    #[arg(long, value_name = "RUTA")]
    frase_archivo: Option<PathBuf>,
    /// SOLO PARA PRUEBAS: lee la frase de QUANTIC_MNEMONIC (con un aviso). El entorno lo ven
    /// los procesos hijos y /proc/<pid>/environ.
    #[arg(long, conflicts_with = "frase_archivo")]
    frase_del_entorno_para_pruebas: bool,
    /// Pide la contraseña BIP-39 (la «palabra 25») sin eco. Otra contraseña da otra cartera.
    #[arg(long)]
    contrasena: bool,
    /// Lee la contraseña BIP-39 de este archivo (solo Unix, permisos 0600 o 0400).
    #[arg(long, value_name = "RUTA", conflicts_with = "contrasena")]
    contrasena_archivo: Option<PathBuf>,
}

impl FraseArgs {
    fn fuente(&self) -> FuenteFrase {
        match (&self.frase_archivo, self.frase_del_entorno_para_pruebas) {
            (Some(p), _) => FuenteFrase::Archivo(p.clone()),
            (None, true) => FuenteFrase::EntornoDePruebas,
            (None, false) => FuenteFrase::Terminal,
        }
    }

    fn fuente_contrasena(&self) -> FuenteContrasena {
        match (&self.contrasena_archivo, self.contrasena) {
            (Some(p), _) => FuenteContrasena::Archivo(p.clone()),
            (None, true) => FuenteContrasena::Terminal,
            (None, false) => FuenteContrasena::Ninguna,
        }
    }

    /// Frase y contraseña, borradas de la memoria al soltarlas. Nunca se imprimen.
    fn leer(&self) -> anyhow::Result<(Zeroizing<String>, Zeroizing<String>)> {
        let f = secreto::frase(&self.fuente())?;
        let c = secreto::contrasena(&self.fuente_contrasena())?;
        Ok((f, c))
    }
}

#[derive(clap::Args)]
struct CarteraArgs {
    /// Cuenta (la misma de `address --account`).
    #[arg(long, default_value_t = 0)]
    cuenta: u32,
    /// Salida en JSON (para scripts).
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    s: FraseArgs,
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
            let rpc = Rpc::for_network(&net, cli.rpc, cli.token, &cli.datadir)?;
            let resp = rpc.call_raw(&method, parse_params(&params)?).await?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Cmd::NewWallet => {
            let (_, phrase) = Wallet::generate()?;
            println!("{}", phrase.as_str());
        }
        Cmd::Address {
            index,
            account,
            hrp,
            s,
        } => {
            let params = pick_network(cli.network.as_deref(), hrp.as_deref())?;
            let hrp = params.hrp;
            let (frase, contrasena) = s.leer()?;
            let w = Wallet::from_mnemonic(&frase, &contrasena)?;
            let path = WalletPath::receive(params.bip44_coin_type, account, index)?;
            // Hoja de recuperación estándar de la red (S6).
            let k = w.keys(&path, params.recovery_params)?;
            let a = address::encode(hrp, &commitment(&k))
                .ok_or_else(|| anyhow::anyhow!("hrp inválido"))?;
            // La ruta va a stderr: stdout queda solo con la dirección, para los scripts.
            eprintln!("{path}");
            println!("{a}");
        }
        Cmd::Saldo { c } => {
            cartera_cmd(
                Accion::Saldo,
                c,
                cli.network,
                cli.rpc,
                cli.token,
                cli.datadir,
            )
            .await?
        }
        Cmd::ListarUtxo { c } => {
            cartera_cmd(
                Accion::ListarUtxo,
                c,
                cli.network,
                cli.rpc,
                cli.token,
                cli.datadir,
            )
            .await?
        }
        Cmd::Historial { c } => {
            cartera_cmd(
                Accion::Historial,
                c,
                cli.network,
                cli.rpc,
                cli.token,
                cli.datadir,
            )
            .await?
        }
        Cmd::Enviar {
            destino,
            monto,
            tarifa,
            c,
        } => {
            let a = Accion::Enviar {
                destino,
                monto,
                tarifa,
            };
            cartera_cmd(a, c, cli.network, cli.rpc, cli.token, cli.datadir).await?
        }
    }
    Ok(())
}

/// Pide «si» por la entrada estándar.
fn confirmar(e: &Envio) -> anyhow::Result<bool> {
    eprintln!("Resumen del envío:");
    eprintln!("  destino:  {}", e.destino);
    eprintln!("  monto:    {} QTIC", format_qtic(e.monto));
    eprintln!(
        "  tarifa:   {} QTIC ({} quanta/vB × {} vB)",
        format_qtic(e.tarifa),
        e.tasa,
        e.vsize
    );
    match &e.direccion_cambio {
        Some(d) => eprintln!("  cambio:   {} QTIC a {d}", format_qtic(e.cambio)),
        None => eprintln!("  cambio:   ninguno (lo que sobra va a la tarifa)"),
    }
    eprintln!("  entradas: {}", e.entradas);
    eprint!("¿Enviar? Escriba «si» para confirmar: ");
    let mut l = String::new();
    std::io::stdin().lock().read_line(&mut l)?;
    let r = l.trim().to_lowercase();
    Ok(r == "si" || r == "sí")
}

/// Comando de cartera.
enum Accion {
    Saldo,
    ListarUtxo,
    Historial,
    Enviar {
        destino: String,
        monto: String,
        tarifa: Option<u64>,
    },
}

async fn cartera_cmd(
    accion: Accion,
    args: CarteraArgs,
    network: Option<String>,
    url: Option<String>,
    token: Option<String>,
    datadir: PathBuf,
) -> anyhow::Result<()> {
    let net = pick_network(network.as_deref(), None)?;
    let json_out = args.json;
    let rpc = Rpc::for_network(&net, url, token, &datadir)?;
    let mut w = {
        let (frase, contrasena) = args.s.leer()?;
        Cartera::new(net.clone(), &frase, &contrasena, args.cuenta)?
    };
    match accion {
        Accion::Saldo => {
            w.historial(&rpc).await?;
            let s = cartera::saldo(&w.monedas(&rpc).await?);
            if json_out {
                println!(
                    "{}",
                    json!({
                        "confirmado": s.confirmado,
                        "inmaduro": s.inmaduro,
                        "sin_confirmar": s.sin_confirmar as i64,
                    })
                );
            } else {
                println!(
                    "confirmado:    {} QTIC (gastable)",
                    format_qtic(s.confirmado)
                );
                println!(
                    "inmaduro:      {} QTIC (coinbase de menos de {} bloques)",
                    format_qtic(s.inmaduro),
                    net.coinbase_maturity
                );
                println!(
                    "sin confirmar: {} QTIC (neto de la mempool)",
                    format_signed(s.sin_confirmar)
                );
            }
        }
        Accion::ListarUtxo => {
            w.historial(&rpc).await?;
            let ms = w.monedas(&rpc).await?;
            if json_out {
                let v: Vec<Value> = ms
                    .iter()
                    .map(|m| {
                        json!({
                            "txid": m.outpoint.txid.to_string(),
                            "vout": m.outpoint.vout,
                            "value": m.value,
                            "height": m.height,
                            "confirmations": m.confirmations,
                            "coinbase": m.coinbase,
                            "mature": m.mature,
                            "spent_in_mempool": m.spent_in_mempool,
                        })
                    })
                    .collect();
                println!("{}", Value::Array(v));
            } else {
                for m in &ms {
                    let mut notas = Vec::new();
                    if m.height.is_none() {
                        notas.push("sin confirmar");
                    }
                    if m.coinbase {
                        notas.push("coinbase");
                    }
                    if m.height.is_some() && !m.mature {
                        notas.push("inmadura");
                    }
                    if m.spent_in_mempool {
                        notas.push("gastada en la mempool");
                    }
                    println!(
                        "{}:{}  {} QTIC  {} conf.  {}",
                        m.outpoint.txid,
                        m.outpoint.vout,
                        format_qtic(m.value),
                        m.confirmations,
                        notas.join(", ")
                    );
                }
                if ms.is_empty() {
                    println!("(sin monedas)");
                }
            }
        }
        Accion::Historial => {
            let (movs, _) = w.historial(&rpc).await?;
            if json_out {
                let v: Vec<Value> = movs
                    .iter()
                    .map(|m| {
                        json!({
                            "txid": m.txid,
                            "height": m.height,
                            "confirmations": m.confirmations,
                            "coinbase": m.coinbase,
                            "received": m.received,
                            "sent": m.sent,
                        })
                    })
                    .collect();
                println!("{}", Value::Array(v));
            } else {
                for m in &movs {
                    let donde = m
                        .height
                        .map_or("mempool".to_string(), |h| format!("altura {h}"));
                    println!(
                        "{donde:>14}  {}  {} QTIC{}",
                        m.txid,
                        format_signed(m.neto()),
                        if m.coinbase { "  (coinbase)" } else { "" }
                    );
                }
                if movs.is_empty() {
                    println!("(sin movimientos)");
                }
            }
        }
        Accion::Enviar {
            destino,
            monto,
            tarifa,
        } => {
            let monto = parse_qtic(&monto).map_err(|e| anyhow::anyhow!(e))?;
            let e = w.preparar_envio(&rpc, &destino, monto, tarifa).await?;
            if !confirmar(&e)? {
                anyhow::bail!("cancelado: no se envió nada");
            }
            let txid = cartera::enviar(&rpc, &e).await?;
            println!("{txid}");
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
        use quantic_cli::rpc::cookie_path;
        use std::path::Path;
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
