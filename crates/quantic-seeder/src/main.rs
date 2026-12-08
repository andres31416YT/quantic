//! `quantic-seeder`: rastrea la red y sirve nodos vivos por DNS firmado.
use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, bail};
use clap::Parser;
use hickory_proto::dnssec::{DigestType, rdata::DS};
use hickory_server::Server;
use parking_lot::Mutex;
use quantic_consensus::Network;
use quantic_p2p::{
    banman::BanMan,
    peer::{LocalNonces, PeerContext, Timeouts, unix_now},
    store,
};
use quantic_seeder::{
    config::Config,
    crawler::{self, ProbeTiming},
    db::{Rules, SeedDb},
    zone::{SeedHandler, ZoneKey, build_zone, select_answers},
};
use tokio::net::{TcpListener, UdpSocket};
use tracing::{info, warn};

/// Sembrador DNS de Quantic.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Archivo de configuración TOML.
    #[arg(long, default_value = "quantic-seeder.toml")]
    config: PathBuf,
}

/// En Linux, el UID efectivo desde `/proc` (sin código inseguro).
fn running_as_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(2).map(|u| u == "0"))
        })
        .unwrap_or(false)
}

fn load_or_create_key(path: &std::path::Path) -> anyhow::Result<ZoneKey> {
    if let Some(der) = store::read_limited(path) {
        return ZoneKey::from_pkcs8(der).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()));
    }
    let k = ZoneKey::generate().map_err(|e| anyhow::anyhow!(e))?;
    store::write_atomic(path, k.pkcs8()).context("guardar la llave de la zona")?;
    warn!(
        "llave de zona nueva en {}: publique el DS en la zona padre",
        path.display()
    );
    Ok(k)
}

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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();
    if running_as_root() {
        bail!("no corra el sembrador como root: escuche en un puerto alto y redirija el 53");
    }
    let text = std::fs::read_to_string(&args.config)
        .with_context(|| format!("leer {}", args.config.display()))?;
    let cfg = Config::parse(&text).map_err(|e| anyhow::anyhow!(e))?;
    let params = cfg.params().map_err(|e| anyhow::anyhow!(e))?;
    let info = cfg.zone_info().map_err(|e| anyhow::anyhow!(e))?;
    std::fs::create_dir_all(&cfg.datadir)?;

    let key = load_or_create_key(&cfg.datadir.join("zsk.pk8"))?;
    let dnskey = key.dnskey().map_err(|e| anyhow::anyhow!(e))?;
    let ds = DS::from_key(
        &key.public_key().map_err(|e| anyhow::anyhow!(e))?,
        &info.origin,
        DigestType::SHA256,
    )?;
    info!(zone = %info.origin, "DNSKEY {dnskey}");
    info!(zone = %info.origin, "DS {ds}");

    let rules = Rules {
        port: Some(params.default_port),
        allow_local: params.network == Network::Regtest,
    };
    let db_path = cfg.datadir.join("seeds.dat");
    let mut db = SeedDb::new(rules);
    let loaded = db.load(&db_path);
    let added = db.add(cfg.seeds.iter().copied());
    info!(loaded, added, "nodos iniciales");
    let db = Arc::new(Mutex::new(db));

    let ctx = Arc::new(PeerContext {
        params: params.clone(),
        height: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        addr_from: SocketAddr::from(([0, 0, 0, 0], 0)),
        relay: false,
        nonces: Arc::new(LocalNonces::default()),
        banman: Arc::new(BanMan::in_memory()),
        timeouts: Timeouts::default(),
        services: quantic_p2p::peer::NODE_NETWORK,
    });
    tokio::spawn(crawler::run(
        db.clone(),
        ctx,
        cfg.concurrency,
        ProbeTiming::default(),
    ));

    let handler = SeedHandler::new(info.origin.clone());
    handler.publish(
        build_zone(&info, unix_now() as u32, &[], Some(&key)).map_err(|e| anyhow::anyhow!(e))?,
    );
    let mut server = Server::new(handler.clone());
    server.register_socket(UdpSocket::bind(cfg.dns_listen).await?);
    server.register_listener(
        TcpListener::bind(cfg.dns_listen).await?,
        Duration::from_secs(5),
        64,
    );
    info!(listen = %cfg.dns_listen, "DNS autoritativo en marcha");

    let mut refresh = tokio::time::interval(Duration::from_secs(cfg.refresh_secs));
    let mut dump = tokio::time::interval(Duration::from_secs(600));
    let stop = shutdown_signal();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            _ = refresh.tick() => {
                let now = unix_now();
                let (good, known) = {
                    let d = db.lock();
                    (d.good(now), d.len())
                };
                let sel = select_answers(&good);
                match build_zone(&info, now as u32, &sel, Some(&key)) {
                    Ok(z) => handler.publish(z),
                    Err(e) => warn!("no se pudo firmar la zona: {e}"),
                }
                info!(known, good = good.len(), served = sel.len(), "zona renovada");
            }
            _ = dump.tick() => {
                if let Err(e) = db.lock().save(&db_path) {
                    warn!("no se pudo guardar {}: {e}", db_path.display());
                }
            }
            () = &mut stop => break,
        }
    }
    db.lock().save(&db_path)?;
    server.shutdown_gracefully().await?;
    Ok(())
}
