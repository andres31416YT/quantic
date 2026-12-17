//! quantic-ckp — herramienta sin conexión de los custodios de checkpoints. Ver la
//! documentación del crate y `docs/checkpoints.md`.
use std::{io::Write, path::PathBuf};

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use quantic_ckp::{
    CustodianKey, combine, network, sig_from_hex, sig_to_hex, signer_json, signers_from_json,
    valid_signers,
};
use quantic_consensus::checkpoint::{self, Checkpoint};
use quantic_primitives::{Decodable, Encodable, Hash48};

#[derive(Parser)]
#[command(
    name = "quantic-ckp",
    version,
    about = "Checkpoints de Quantic: herramienta de los custodios (sin red)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Genera una llave nueva en `--out` (no pisa un archivo existente) y muestra las públicas.
    Keygen {
        #[arg(long)]
        out: PathBuf,
    },
    /// Muestra las llaves públicas de una llave.
    Pubkey {
        #[arg(long)]
        key: PathBuf,
    },
    /// Muestra el mensaje que se firma para (red, altura, bloque).
    Message {
        #[arg(long)]
        network: String,
        #[arg(long)]
        height: u64,
        #[arg(long)]
        block: String,
    },
    /// Firma (red, altura, bloque) como custodio número `--signer`. Imprime la firma en hex.
    Sign {
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        signer: u8,
        #[arg(long)]
        network: String,
        #[arg(long)]
        height: u64,
        #[arg(long)]
        block: String,
    },
    /// Junta firmas (hex, o `@archivo`) en un checkpoint. Imprime el checkpoint en hex.
    Combine {
        #[arg(long)]
        height: u64,
        #[arg(long)]
        block: String,
        sigs: Vec<String>,
    },
    /// Calcula sin conexión el génesis de una red con esa hora y ese mensaje (ceremonia §3.3 y
    /// verificación §4). Imprime JSON; no escribe archivos ni cambia el código. El mensaje va
    /// en `--note` (texto) o `--note-hex`: ASCII imprimible, 1 a 80 bytes.
    Genesis {
        #[arg(long)]
        network: String,
        /// Hora del encabezado, segundos Unix (UTC).
        #[arg(long)]
        time: u64,
        #[arg(
            long,
            conflicts_with = "note_hex",
            required_unless_present = "note_hex"
        )]
        note: Option<String>,
        #[arg(long)]
        note_hex: Option<String>,
    },
    /// Verifica un checkpoint (hex, o `@archivo`). Con `--signers` usa esa lista de llaves
    /// públicas (JSON) en vez de la de la red, y `--threshold` cambia el umbral.
    Verify {
        #[arg(long)]
        network: String,
        #[arg(long)]
        signers: Option<PathBuf>,
        #[arg(long)]
        threshold: Option<usize>,
        checkpoint: String,
    },
}

fn block_id(s: &str) -> anyhow::Result<Hash48> {
    let b = hex::decode(s.trim()).context("id de bloque en hex")?;
    Hash48::from_slice(&b).context("el id de bloque tiene 48 bytes")
}

fn arg_or_file(s: &str) -> anyhow::Result<String> {
    match s.strip_prefix('@') {
        Some(f) => std::fs::read_to_string(f).with_context(|| format!("no se pudo leer {f}")),
        None => Ok(s.to_string()),
    }
}

fn write_new_secret(path: &PathBuf, text: &str) -> anyhow::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o
        .open(path)
        .with_context(|| format!("no se pudo crear {} (¿ya existe?)", path.display()))?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().cmd {
        Cmd::Keygen { out } => {
            let k = CustodianKey::generate()?;
            write_new_secret(&out, &k.to_file())?;
            eprintln!(
                "Llave escrita en {} (solo legible por usted). Haga una copia en papel y no la \
                 saque de esta máquina.",
                out.display()
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&signer_json(&k.public()))?
            );
        }
        Cmd::Pubkey { key } => {
            let k = CustodianKey::from_file(&std::fs::read_to_string(&key)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&signer_json(&k.public()))?
            );
        }
        Cmd::Message {
            network: n,
            height,
            block,
        } => {
            let p = network(&n)?;
            println!("{}", checkpoint::message(&p, height, &block_id(&block)?));
        }
        Cmd::Sign {
            key,
            signer,
            network: n,
            height,
            block,
        } => {
            let p = network(&n)?;
            let id = block_id(&block)?;
            let k = CustodianKey::from_file(&std::fs::read_to_string(&key)?)?;
            if let Some(expected) = p.checkpoint_signers.get(signer as usize)
                && expected.mldsa_pk != k.public().mldsa_pk
            {
                bail!("esta llave no es la del custodio {signer} de {n}");
            }
            eprintln!("Firmando: red {n}, altura {height}, bloque {id}, custodio {signer}");
            let sig = k.sign(&p, height, &id, signer)?;
            println!("{}", sig_to_hex(&sig));
        }
        Cmd::Combine {
            height,
            block,
            sigs,
        } => {
            let sigs = sigs
                .iter()
                .map(|s| sig_from_hex(&arg_or_file(s)?))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let cp = combine(height, block_id(&block)?, sigs)?;
            eprintln!("{} firmas", cp.sigs.len());
            println!("{}", hex::encode(cp.to_bytes()));
        }
        Cmd::Genesis {
            network: n,
            time,
            note,
            note_hex,
        } => {
            let p = network(&n)?;
            let note = match (note, note_hex) {
                (Some(t), None) => t.into_bytes(),
                (None, Some(h)) => hex::decode(h.trim()).context("--note-hex no es hex")?,
                _ => bail!("use --note o --note-hex (uno de los dos)"),
            };
            if p.network != quantic_consensus::Network::Regtest {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let c = quantic_consensus::lanzamiento::comprobacion_hora_genesis(
                    Some(&quantic_consensus::genesis::GenesisSpec {
                        time,
                        note: b"",
                        id: quantic_primitives::Hash48::ZERO,
                    }),
                    now,
                );
                if !c.ok {
                    // Aviso, no error: este comando también sirve para verificar después un
                    // génesis ya publicado (ceremonia-genesis.md §4).
                    eprintln!(
                        "AVISO: en la ceremonia, la hora del génesis tiene que ser la del arranque \
                         real de la red (docs/dificultad-inicial.md). {}",
                        c.detalle
                    );
                }
                eprintln!("Calculando el génesis de {n}: con su dificultad puede tardar minutos…");
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&quantic_ckp::genesis_json(&p, time, &note)?)?
            );
        }
        Cmd::Verify {
            network: n,
            signers,
            threshold,
            checkpoint: c,
        } => {
            let mut p = network(&n)?;
            if let Some(f) = signers {
                let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f)?)?;
                p.checkpoint_signers = signers_from_json(&v)?;
            }
            if let Some(t) = threshold {
                p.checkpoint_threshold = t;
            }
            let raw = hex::decode(arg_or_file(&c)?.trim()).context("checkpoint en hex")?;
            let cp = Checkpoint::from_bytes(&raw)
                .map_err(|e| anyhow::anyhow!("checkpoint mal formado: {e}"))?;
            let ok = valid_signers(&cp, &p);
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "height": cp.height,
                    "hash": cp.block_id.to_string(),
                    "valid_signers": ok,
                    "threshold": p.checkpoint_threshold,
                    "valid": p.checkpoint_threshold > 0 && ok.len() >= p.checkpoint_threshold,
                }))?
            );
            if p.checkpoint_threshold == 0 || ok.len() < p.checkpoint_threshold {
                std::process::exit(1);
            }
        }
    }
    Ok(())
}
