//! quanticd — nodo completo de Quantic.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicU64},
};

use clap::Parser;
use quantic_chainstate::Chain;
use quantic_consensus::ChainParams;
use quantic_p2p::{
    banman::BanMan,
    connman::{ConnMan, ConnManConfig},
    peer::{LocalNonces, PeerContext, PeerEvent, Timeouts, unix_now},
};
use quantic_storage::{KvStore, MemoryStore};
use tokio::{net::TcpListener, sync::mpsc};
use tracing::{debug, error, info};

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
    /// Conectar solo a esta dirección (se puede repetir). Para pruebas.
    #[arg(long)]
    connect: Vec<String>,
    /// Conexión manual permanente, fuera del límite de salientes (se puede repetir).
    #[arg(long)]
    addnode: Vec<String>,
}

/// Convierte `ip`, `ip:puerto` o `host[:puerto]` en direcciones (con el puerto de la red si falta).
async fn resolve(list: &[String], default_port: u16) -> Vec<std::net::SocketAddr> {
    let mut out = Vec::new();
    for s in list {
        if let Ok(a) = s.parse::<std::net::SocketAddr>() {
            out.push(a);
            continue;
        }
        if let Ok(ip) = s.parse::<std::net::IpAddr>() {
            out.push(std::net::SocketAddr::new(ip, default_port));
            continue;
        }
        let query = if s.contains(':') {
            s.clone()
        } else {
            format!("{s}:{default_port}")
        };
        match tokio::net::lookup_host(query).await {
            Ok(it) => out.extend(it),
            Err(e) => tracing::warn!("no se pudo resolver {s}: {e}"),
        }
    }
    out
}

/// Semillas mínimas de mainnet: sin ellas un nodo nuevo no tiene forma de encontrar pares.
const MIN_DNS_SEEDS: usize = 3;
/// Lista fija mínima de mainnet.
const MIN_FIXED_SEEDS: usize = 6;

/// Un binario de producción no arranca mainnet sin forma de encontrar pares: hacen falta al
/// menos 3 semillas DNS o 6 direcciones fijas.
fn check_bootstrap(params: &ChainParams) -> anyhow::Result<()> {
    if cfg!(feature = "production")
        && params.network == quantic_consensus::Network::Mainnet
        && params.dns_seeds.len() < MIN_DNS_SEEDS
        && params.fixed_seeds.len() < MIN_FIXED_SEEDS
    {
        anyhow::bail!(
            "mainnet sin semillas: hacen falta ≥ {MIN_DNS_SEEDS} semillas DNS o ≥ {MIN_FIXED_SEEDS} \
             direcciones fijas en ChainParams (hay {} y {})",
            params.dns_seeds.len(),
            params.fixed_seeds.len()
        );
    }
    Ok(())
}

/// Espera Ctrl-C o SIGTERM (`docker stop`).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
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
    cfg.connect.extend(args.connect);
    cfg.addnode.extend(args.addnode);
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
    check_bootstrap(&params)?;
    let chain = Chain::open(open_store(&cfg)?, params.clone())?;
    match chain.tip() {
        Some(t) => info!(height = t.height, tip = %t.id, "cadena cargada"),
        // SUPUESTO S4: mainnet y testnet arrancan sin génesis hasta la ceremonia.
        None => tracing::warn!("esta red no tiene génesis todavía: el nodo corre sin cadena"),
    }
    let height = Arc::new(AtomicU64::new(chain.height()));
    info!(network = cfg.network, p2p = %cfg.listen, rpc = %cfg.rpc_listen, "iniciando quanticd");

    // P2P: gestor de conexiones (≥ 10 salientes completas + 2 solo-bloques, entrantes, libreta).
    let banman = Arc::new(BanMan::load(&cfg.datadir.join("banlist.dat"), unix_now()));
    let ctx = PeerContext {
        params: params.clone(),
        height,
        addr_from: cfg.listen,
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman,
        timeouts: Timeouts::default(),
    };
    let port = params.default_port;
    let cm_cfg = ConnManConfig {
        outbound_full: cfg.outbound,
        connect: resolve(&cfg.connect, port).await,
        addnode: resolve(&cfg.addnode, port).await,
        seeds: resolve(&cfg.seeds, port).await,
        datadir: Some(cfg.datadir.clone()),
        advertise: (!cfg.listen.ip().is_unspecified()).then_some(cfg.listen),
        dns_seeds: params.dns_seeds.iter().map(|s| (*s).to_string()).collect(),
        fixed_seeds: params.fixed_seeds.to_vec(),
        dnsseed: cfg.dnsseed,
        fixedseeds: cfg.fixedseeds,
        resolver: if cfg.dnsseed && !params.dns_seeds.is_empty() {
            match quantic_p2p::dns::HickorySeedResolver::system() {
                Ok(r) => Some(Arc::new(r)),
                Err(e) => {
                    tracing::warn!("sin resolvedor DNS ({e}); no se usarán semillas DNS");
                    None
                }
            }
        } else {
            None
        },
        ..ConnManConfig::default()
    };
    let (tx, mut rx) = mpsc::channel(1024);
    let connman = ConnMan::start(ctx, cm_cfg, tx);
    connman.listen(TcpListener::bind(cfg.listen).await?);

    let node = node::Node::new(
        params.clone(),
        chain,
        cfg.mempool_mb * 1024 * 1024,
        connman.clone(),
    );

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

    // Bucle principal: aquí se enrutan bloques y transacciones a validación.
    let stop = shutdown_signal();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                None => break,
                Some(PeerEvent::Ready { addr, info, .. }) => {
                    debug!(%addr, version = info.version, height = info.start_height, "par listo");
                }
                Some(PeerEvent::Disconnected(addr, why)) => debug!(%addr, %why, "par desconectado"),
                Some(PeerEvent::Message(addr, m)) => debug!(%addr, ?m, "mensaje"),
            },
            () = &mut stop => {
                info!("apagando: se guardan peers.dat y anchors.dat");
                break;
            }
        }
    }
    connman.shutdown();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regtest_y_testnet_arrancan_sin_semillas() {
        assert!(check_bootstrap(&ChainParams::regtest()).is_ok());
        assert!(check_bootstrap(&ChainParams::testnet()).is_ok());
    }

    /// Falla a propósito mientras mainnet no tenga semillas: así no se puede dar por bueno un
    /// binario de producción de mainnet sin forma de arrancar. Correr con
    /// `cargo test -p quantic-node --features production`.
    #[cfg(feature = "production")]
    #[test]
    fn mainnet_de_produccion_tiene_semillas() {
        let p = ChainParams::mainnet();
        assert!(
            p.dns_seeds.len() >= MIN_DNS_SEEDS || p.fixed_seeds.len() >= MIN_FIXED_SEEDS,
            "mainnet tiene {} semillas DNS y {} fijas",
            p.dns_seeds.len(),
            p.fixed_seeds.len()
        );
        assert!(check_bootstrap(&p).is_ok());
    }
}
