//! quanticd — nodo completo de Quantic.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use clap::Parser;
use quantic_chainstate::ChainState;
use quantic_consensus::ChainParams;
use quantic_storage::{KvStore, MemoryStore};
use tokio::{net::TcpListener, sync::mpsc};
use tracing::{error, info};

mod config;
mod node;

/// Argumentos de línea de comandos.
#[derive(Parser, Debug)]
#[command(
    name = "quanticd",
    version,
    about = "Nodo completo de Quantic (blockchain post-cuántica)"
)]
struct Args {
    /// Archivo de configuración TOML.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Red (sobrescribe la configuración).
    #[arg(long)]
    network: Option<String>,
}

fn open_store(_cfg: &config::Config) -> anyhow::Result<Arc<dyn KvStore>> {
    #[cfg(feature = "production")]
    {
        let path = _cfg.datadir.join("chain");
        return Ok(Arc::new(quantic_storage::rocks::RocksStore::open(&path)?));
    }
    #[allow(unreachable_code)]
    Ok(Arc::new(MemoryStore::default()))
}

/// Escribe el token RPC en `<datadir>/.cookie`; en Unix solo lo puede leer el usuario (0600).
/// Se reemplaza en cada arranque, así un token viejo deja de servir.
fn write_cookie(datadir: &Path, token: &str) -> anyhow::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(datadir)?;
    let path = datadir.join(".cookie");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        opts.mode(0o600);
        // Si ya existía con otros permisos, `mode` no los cambia: se corrigen aquí.
        if path.exists() {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    opts.open(&path)?.write_all(token.as_bytes())?;
    Ok(path)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args = Args::parse();
    let mut cfg = config::Config::load(args.config.as_deref())?;
    if let Some(n) = args.network {
        cfg.network = n;
    }
    let params = match cfg.network.as_str() {
        "mainnet" => ChainParams::mainnet(),
        "testnet" => ChainParams::testnet(),
        "regtest" => ChainParams::regtest(),
        other => anyhow::bail!("red desconocida: {other}"),
    };
    if params.network == quantic_consensus::Network::Mainnet && !cfg!(feature = "production") {
        anyhow::bail!(
            "mainnet exige compilar con --features production (RocksDB + verificación doble)"
        );
    }
    let node = node::Node::new(
        params.clone(),
        ChainState::new(open_store(&cfg)?),
        cfg.mempool_mb * 1024 * 1024,
    );
    info!(network = cfg.network, p2p = %cfg.listen, rpc = %cfg.rpc_listen, "iniciando quanticd");

    // RPC: token aleatorio escrito en <datadir>/.cookie (solo legible por el usuario).
    let token = hex::encode(quantic_crypto::rng::array::<32>()?);
    let cookie = write_cookie(&cfg.datadir, &token)?;
    info!(cookie = %cookie.display(), "token RPC escrito");
    let rpc_node: Arc<dyn quantic_rpc::RpcBackend> = node.clone();
    let rpc_addr = cfg.rpc_listen;
    tokio::spawn(async move {
        if let Err(e) = quantic_rpc::serve(rpc_addr, rpc_node, token).await {
            error!("RPC detenido: {e}");
        }
    });

    // P2P: aceptar entrantes; el gestor de salientes (≥ 10) vive en quantic-p2p (tarea M0-5).
    let (tx, mut rx) = mpsc::channel(1024);
    let listener = TcpListener::bind(cfg.listen).await?;
    let p = params.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, addr)) = listener.accept().await else {
                continue;
            };
            info!(%addr, "conexión entrante");
            tokio::spawn(quantic_p2p::peer::run_peer(
                stream,
                false,
                p.clone(),
                0,
                tx.clone(),
            ));
        }
    });

    // Bucle principal: aquí se enrutan bloques y transacciones a validación.
    while let Some(ev) = rx.recv().await {
        tracing::debug!(?ev, "evento de red");
    }
    Ok(())
}
