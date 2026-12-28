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
    peer::{LocalNonces, PeerContext, Timeouts, unix_now},
};
use quantic_storage::{KvStore, MemoryStore};
use tokio::{net::TcpListener, sync::mpsc};
use tracing::{error, info, warn};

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
    /// Solo lista lo que falta para lanzar la red (✓ / ✗) y termina: 0 si está lista, 1 si
    /// falta algo. No abre la base, no escucha en ningún puerto, no se conecta a nadie y no
    /// escribe nada en disco.
    #[arg(long)]
    verificar_lanzamiento: bool,
    /// Con `--verificar-lanzamiento`: omite la comprobación de la hora del génesis (que solo
    /// tiene sentido en el momento del lanzamiento). Para systemd y para los nodos que se suman
    /// a una red que ya arrancó.
    #[arg(long, requires = "verificar_lanzamiento")]
    ya_arrancada: bool,
}

/// Resuelve `ip`, `ip:puerto` o `host[:puerto]` (con el puerto de la red si falta).
async fn resolve_one(s: &str, default_port: u16) -> std::io::Result<Vec<std::net::SocketAddr>> {
    if let Ok(a) = s.parse::<std::net::SocketAddr>() {
        return Ok(vec![a]);
    }
    if let Ok(ip) = s.parse::<std::net::IpAddr>() {
        return Ok(vec![std::net::SocketAddr::new(ip, default_port)]);
    }
    let query = if s.contains(':') {
        s.to_string()
    } else {
        format!("{s}:{default_port}")
    };
    Ok(tokio::net::lookup_host(query).await?.collect())
}

/// Convierte una lista de direcciones o nombres; los que no resuelven se avisan y se omiten.
async fn resolve(list: &[String], default_port: u16) -> Vec<std::net::SocketAddr> {
    let mut out = Vec::new();
    for s in list {
        match resolve_one(s, default_port).await {
            Ok(v) => out.extend(v),
            Err(e) => tracing::warn!("no se pudo resolver {s}: {e}"),
        }
    }
    out
}

/// Intentos de resolver un `addnode` que no resolvió al arrancar (uno cada 10 s: 1 h).
const ADDNODE_RETRIES: u32 = 360;

/// Como Bitcoin Core, un `addnode` por nombre se sigue intentando aunque al arrancar no
/// resuelva (p. ej. el otro contenedor todavía no existe). Cuando resuelve, se agrega.
fn retry_addnodes(connman: Arc<ConnMan>, pending: Vec<String>, default_port: u16) {
    for name in pending {
        let cm = connman.clone();
        tokio::spawn(async move {
            for _ in 0..ADDNODE_RETRIES {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                if let Ok(v) = resolve_one(&name, default_port).await
                    && !v.is_empty()
                {
                    for a in v {
                        let _ = cm.add_node(a, "add");
                    }
                    info!(%name, "addnode resuelto");
                    return;
                }
            }
            tracing::warn!(%name, "addnode sin resolver tras 1 h; se abandona");
        });
    }
}

/// Imprime las comprobaciones de lanzamiento de la red. Devuelve `true` si está lista.
/// `hora`: `Some(ahora)` agrega la comprobación de la hora del génesis (en el lanzamiento);
/// `None` la omite (`--ya-arrancada`).
fn print_launch_checks(
    params: &ChainParams,
    hora: Option<u64>,
    out: &mut impl std::io::Write,
) -> std::io::Result<bool> {
    let mut checks = quantic_consensus::lanzamiento::comprobaciones_lanzamiento(params);
    if let Some(now) = hora
        && params.network != quantic_consensus::Network::Regtest
    {
        checks.push(quantic_consensus::lanzamiento::comprobacion_hora_genesis(
            quantic_consensus::genesis::genesis_spec(params.network).as_ref(),
            now,
        ));
    }
    writeln!(out, "Lanzamiento de {}:", params.network.name())?;
    if checks.is_empty() {
        writeln!(
            out,
            "✓ red local: no necesita ceremonia, génesis público ni semillas"
        )?;
    }
    for c in &checks {
        writeln!(out, "{c}")?;
    }
    let ok = checks.iter().all(|c| c.ok);
    writeln!(
        out,
        "{}",
        if ok {
            "Lista para lanzar."
        } else {
            "NO está lista para lanzar."
        }
    )?;
    Ok(ok)
}

/// Un binario de producción no arranca testnet ni mainnet si falta algo para lanzarlas
/// (génesis, 7 custodios, semillas DNS **y** fijas: mainnet ≥ 3 y ≥ 6, testnet ≥ 1 y ≥ 3, …). Sin `production`, testnet
/// sigue arrancando sin cadena, para desarrollo; mainnet ya exige `production`.
fn check_launch(params: &ChainParams, production: bool) -> anyhow::Result<()> {
    if !production {
        return Ok(());
    }
    let falta = quantic_consensus::lanzamiento::pendientes_lanzamiento(params);
    if !falta.is_empty() {
        let lista: Vec<String> = falta.iter().map(ToString::to_string).collect();
        anyhow::bail!(
            "{} no está lista para lanzar; falta:\n  {}\n(quanticd --verificar-lanzamiento \
             --network {} lo lista)",
            params.network.name(),
            lista.join("\n  "),
            params.network.name()
        );
    }
    Ok(())
}

/// En testnet, avisa por stderr que sus monedas no valen nada (siempre visible: no depende de
/// `RUST_LOG`). Solo texto.
fn avisar_red(params: &ChainParams) {
    if params.network == quantic_consensus::Network::Testnet {
        eprintln!("{}", quantic_wallet::AVISO_TESTNET);
    }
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

/// Anota cada `cada_s` segundos la memoria del almacén (`estadisticas_almacen_s`).
fn anotar_memoria(store: Arc<dyn KvStore>, cada_s: u64) {
    const MIB: f64 = 1024.0 * 1024.0;
    std::thread::spawn(move || {
        loop {
            if let Some(m) = store.memoria() {
                info!(
                    memtables_mib = format!("{:.1}", m.memtables as f64 / MIB),
                    inmutables = m.inmutables,
                    cache_bloques_mib = format!("{:.1}", m.cache_bloques as f64 / MIB),
                    lectores_mib = format!("{:.1}", m.lectores as f64 / MIB),
                    sst_mib = format!("{:.1}", m.sst as f64 / MIB),
                    mayor = m.mayor.0,
                    mayor_mib = format!("{:.1}", m.mayor.1 as f64 / MIB),
                    "memoria del almacén"
                );
            }
            std::thread::sleep(std::time::Duration::from_secs(cada_s));
        }
    });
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

/// Lee `fee_estimates.dat`. `None` si no existe; error si está dañado (se ignora con aviso).
fn load_fee_estimates(path: &Path) -> anyhow::Result<Option<quantic_mempool::FeeEstimator>> {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(_) => return Ok(None),
    };
    // Tope antes de leer: el archivo válido mide unos 10 KB.
    if len > 1024 * 1024 {
        anyhow::bail!("fee_estimates.dat demasiado grande");
    }
    let bytes = std::fs::read(path)?;
    Ok(Some(quantic_mempool::FeeEstimator::decode(&bytes)?))
}

/// Guarda `fee_estimates.dat` de forma atómica (temporal + `fsync` + `rename`).
fn save_fee_estimates(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    Ok(quantic_node::mempool_file::write_atomic(path, bytes)?)
}

/// Crea la carpeta de datos de la red; en Unix, solo accesible por el usuario (0700) si es nueva.
fn create_private_dir(dir: &Path) -> anyhow::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
        .map_err(|e| anyhow::anyhow!("no se pudo crear {}: {e}", dir.display()))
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
    if args.verificar_lanzamiento {
        // Antes de tocar nada: solo lee parámetros compilados y los imprime.
        let params = ChainParams::from_name(&cfg.network)
            .ok_or_else(|| anyhow::anyhow!("red desconocida: {}", cfg.network))?;
        avisar_red(&params);
        let hora = (!args.ya_arrancada).then(unix_now);
        let ok = print_launch_checks(&params, hora, &mut std::io::stdout().lock())?;
        std::process::exit(if ok { 0 } else { 1 });
    }
    cfg.connect.extend(args.connect);
    cfg.addnode.extend(args.addnode);
    let params = ChainParams::from_name(&cfg.network).ok_or_else(|| {
        anyhow::anyhow!(
            "red desconocida: {} (use mainnet, testnet o regtest)",
            cfg.network
        )
    })?;
    avisar_red(&params);
    // Desde aquí `cfg.datadir` es la carpeta de la red (`<datadir>/testnet`, …).
    let endpoints = cfg.for_network(&params)?;
    if params.network == quantic_consensus::Network::Mainnet && !cfg!(feature = "production") {
        anyhow::bail!(
            "mainnet exige compilar con --features production (RocksDB + verificación doble)"
        );
    }
    check_launch(&params, cfg!(feature = "production"))?;
    // Una dirección de minería mal escrita se detecta al arrancar, no al primer getauxblock.
    let mining_to = match &cfg.mining_address {
        Some(a) => Some(
            quantic_wallet::address::decode(params.hrp, a)
                .ok_or_else(|| anyhow::anyhow!("mining_address inválida para esta red: {a}"))?,
        ),
        None => None,
    };
    // blocknotify mal escrito se detecta al arrancar, no al primer bloque.
    let blocknotify = cfg
        .blocknotify
        .as_ref()
        .map(|c| quantic_node::avisos::Comando::parse("blocknotify", c))
        .transpose()
        .map_err(|e| anyhow::anyhow!(e))?;
    let txnotify = cfg
        .txnotify
        .as_ref()
        .map(|c| quantic_node::avisos::Comando::parse("txnotify", c))
        .transpose()
        .map_err(|e| anyhow::anyhow!(e))?;
    // rpcauth y rpcwhitelist mal escritos se detectan antes de tocar nada.
    quantic_rpc::Auth::new(String::new(), &cfg.rpcauth, &cfg.rpcwhitelist)
        .map_err(|e| anyhow::anyhow!(e))?;
    // El puerto RPC se abre antes de tocar la carpeta de datos: si no se puede, el nodo termina
    // con error y sin haber abierto la base de datos. Antes seguía encendido sin RPC (#119).
    let rpc_listener = TcpListener::bind(endpoints.rpc).await.map_err(|e| {
        anyhow::anyhow!(
            "no se pudo abrir el puerto RPC {}: {e} (¿otro nodo usa ese puerto? cambie rpc_listen)",
            endpoints.rpc
        )
    })?;
    create_private_dir(&cfg.datadir)?;
    config::check_index_mode(cfg.prune_mb, cfg.txindex, cfg.addrindex)?;
    let store = open_store(&cfg)?;
    if cfg.estadisticas_almacen_s > 0 {
        anotar_memoria(store.clone(), cfg.estadisticas_almacen_s);
    }
    let mut chain = Chain::open(store, params.clone())?;
    // Un nodo que ya podó no tiene los bloques viejos: no puede volver a anunciarse como
    // archivo. Para eso hay que borrar el directorio de datos y sincronizar desde cero.
    config::check_prune_mode(cfg.prune_mb, chain.prune_height()?)?;
    // Índices opcionales: si falta alguno, se reconstruye ahora desde los bloques.
    chain.set_indices(quantic_chainstate::Indices {
        tx: cfg.txindex,
        addr: cfg.addrindex,
    })?;
    match chain.tip() {
        Some(t) => info!(height = t.height, tip = %t.id, "cadena cargada"),
        // SUPUESTO S4: mainnet y testnet arrancan sin génesis hasta la ceremonia.
        None => tracing::warn!("esta red no tiene génesis todavía: el nodo corre sin cadena"),
    }
    let height = Arc::new(AtomicU64::new(chain.height()));
    info!(
        network = cfg.network,
        datadir = %cfg.datadir.display(),
        p2p = %endpoints.listen,
        rpc = %endpoints.rpc,
        "iniciando quanticd"
    );

    // P2P: gestor de conexiones (≥ 10 salientes completas + 2 solo-bloques, entrantes, libreta).
    let banman = Arc::new(BanMan::load(&cfg.datadir.join("banlist.dat"), unix_now()));
    let ctx = PeerContext {
        params: params.clone(),
        height,
        addr_from: endpoints.listen,
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman,
        timeouts: Timeouts::default(),
        // Podado: solo garantiza los últimos 1.440 bloques; no se anuncia como nodo completo.
        services: if cfg.prune_mb > 0 {
            quantic_p2p::peer::NODE_NETWORK_LIMITED
        } else {
            quantic_p2p::peer::NODE_NETWORK
        },
    };
    let port = params.default_port;
    let mut addnodes = Vec::new();
    let mut pending = Vec::new();
    for s in &cfg.addnode {
        match resolve_one(s, port).await {
            Ok(v) if !v.is_empty() => addnodes.extend(v),
            Ok(_) | Err(_) => {
                tracing::warn!("addnode {s} no resuelve todavía; se reintenta cada 10 s");
                pending.push(s.clone());
            }
        }
    }
    let cm_cfg = ConnManConfig {
        outbound_full: cfg.outbound,
        connect: resolve(&cfg.connect, port).await,
        addnode: addnodes,
        seeds: resolve(&cfg.seeds, port).await,
        datadir: Some(cfg.datadir.clone()),
        advertise: (!endpoints.listen.ip().is_unspecified()).then_some(endpoints.listen),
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
    let (tx, rx) = mpsc::channel(1024);
    let connman = ConnMan::start(ctx, cm_cfg, tx);
    connman.listen(TcpListener::bind(endpoints.listen).await?);
    retry_addnodes(connman.clone(), pending, port);

    let chain = Arc::new(parking_lot::Mutex::new(chain));
    let mut mp = quantic_mempool::Mempool::new(cfg.mempool_mb * 1024 * 1024);
    // Solo con txnotify se registran las tx que entran (para avisar de las de la cartera).
    mp.log_accepted(txnotify.is_some());
    let fee_path = cfg.datadir.join("fee_estimates.dat");
    match load_fee_estimates(&fee_path) {
        Ok(Some(e)) => *mp.estimator_mut() = e,
        Ok(None) => {}
        Err(e) => warn!("{e}; se empieza sin estimaciones"),
    }
    let mempool_path = quantic_node::mempool_file::path(&cfg.datadir);
    if cfg.persistmempool {
        let max = u64::try_from(cfg.mempool_mb.saturating_mul(1024 * 1024)).unwrap_or(u64::MAX);
        match quantic_node::mempool_file::load(
            &mempool_path,
            &chain.lock(),
            &mut mp,
            unix_now(),
            max,
        ) {
            Ok(Some(s)) => info!(
                leidas = s.read,
                aceptadas = s.accepted,
                caducas = s.expired,
                descartadas = s.read - s.accepted - s.expired,
                "mempool.dat recargada y revalidada"
            ),
            Ok(None) => {}
            Err(e) => warn!("{e}; se empieza con la mempool vacía"),
        }
    }
    let mempool = Arc::new(parking_lot::Mutex::new(mp));
    let (announce_tx, announce_rx) = mpsc::channel(4096);
    let node = node::Node::new(
        params.clone(),
        chain.clone(),
        mempool.clone(),
        connman.clone(),
        announce_tx,
        node::NodeOptions {
            mining_to,
            prune: cfg.prune_mb > 0,
        },
    );

    // RPC: token aleatorio escrito en <datadir>/.cookie (solo legible por el usuario).
    let token = hex::encode(quantic_crypto::rng::array::<32>()?);
    let cookie = write_cookie(&cfg.datadir, &token)?;
    info!(cookie = %cookie.display(), "token RPC escrito");
    if let Some(cmd) = &blocknotify {
        quantic_node::avisos::spawn_blocknotify(&node.avisos, cmd.clone());
        info!(programa = %cmd.programa.display(), "blocknotify activo");
    }
    if let Some(cmd) = &txnotify {
        quantic_node::avisos::spawn_txnotify(&node.avisos, cmd.clone());
        info!(programa = %cmd.programa.display(), "txnotify activo");
    }
    let auth = quantic_rpc::Auth::new(token, &cfg.rpcauth, &cfg.rpcwhitelist)
        .map_err(|e| anyhow::anyhow!(e))?;
    for u in auth.users() {
        match &u.whitelist {
            Some(w) => {
                info!(usuario = %u.name, metodos = w.len(), "usuario RPC con lista de métodos")
            }
            None => info!(usuario = %u.name, "usuario RPC sin lista: puede todo"),
        }
    }
    let rpc_node: Arc<dyn quantic_rpc::RpcBackend> = node.clone();
    tokio::spawn(async move {
        if let Err(e) = quantic_rpc::serve_on(rpc_listener, rpc_node, auth).await {
            error!("RPC detenido: {e}");
        }
    });

    // Sincronización (M0-2), retransmisión de transacciones y mempool al día con la cadena.
    let sync = tokio::spawn(quantic_node::sync::run(
        quantic_node::sync::Shared {
            chain: chain.clone(),
            mempool: mempool.clone(),
            connman: connman.clone(),
            compact: Default::default(),
            avisos: node.avisos.clone(),
        },
        rx,
        announce_rx,
        quantic_node::sync::SyncConfig {
            prune_bytes: cfg.prune_mb.saturating_mul(1024 * 1024),
            ..quantic_node::sync::SyncConfig::default()
        },
        quantic_node::relay::RelayConfig::default(),
    ));
    shutdown_signal().await;
    info!("apagando: se guardan peers.dat, anchors.dat, fee_estimates.dat y mempool.dat");
    sync.abort();
    connman.shutdown();
    if let Err(e) = save_fee_estimates(&fee_path, &mempool.lock().estimator().encode()) {
        warn!("no se pudo guardar fee_estimates.dat: {e}");
    }
    if cfg.persistmempool {
        let mp = mempool.lock();
        match quantic_node::mempool_file::save(&mempool_path, &mp, params.magic, unix_now()) {
            Ok(()) => info!(tx = mp.len(), "mempool.dat guardada"),
            Err(e) => warn!("no se pudo guardar mempool.dat: {e}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regtest_arranca_siempre() {
        assert!(check_launch(&ChainParams::regtest(), true).is_ok());
        assert!(check_launch(&ChainParams::regtest(), false).is_ok());
    }

    /// Sin `production`, testnet arranca sin cadena (desarrollo). Con `production`, ni testnet
    /// ni mainnet arrancan mientras falte algo, y el error dice qué.
    #[test]
    fn produccion_no_arranca_redes_pendientes() {
        assert!(check_launch(&ChainParams::testnet(), false).is_ok());
        for p in [ChainParams::testnet(), ChainParams::mainnet()] {
            let e = check_launch(&p, true).unwrap_err().to_string();
            assert!(
                e.contains("génesis definido") && e.contains("semillas"),
                "{e}"
            );
            assert!(e.contains("--verificar-lanzamiento"), "{e}");
        }
    }

    #[test]
    fn lista_de_comprobaciones() {
        let mut out = Vec::new();
        assert!(!print_launch_checks(&ChainParams::testnet(), Some(unix_now()), &mut out).unwrap());
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("Lanzamiento de testnet:"), "{s}");
        assert!(
            s.contains("✗ génesis definido") && s.contains("✓ tipo de moneda"),
            "{s}"
        );
        assert!(s.contains("✓ dificultad inicial"), "{s}");
        assert!(s.contains("✗ hora del génesis = arranque real"), "{s}");
        assert!(s.trim_end().ends_with("NO está lista para lanzar."), "{s}");
        // Con --ya-arrancada no se mira la hora.
        let mut out = Vec::new();
        print_launch_checks(&ChainParams::testnet(), None, &mut out).unwrap();
        assert!(!String::from_utf8(out).unwrap().contains("hora del génesis"));
        let mut out = Vec::new();
        assert!(print_launch_checks(&ChainParams::regtest(), Some(unix_now()), &mut out).unwrap());
    }

    /// Fallan a propósito hasta la ceremonia (custodios, génesis y semillas). Las corre a mano
    /// `.github/workflows/lanzamiento.yml`:
    /// `cargo test -p quantic-node --features production -- --ignored listo_para_lanzar`.
    #[test]
    #[ignore = "PENDIENTE(usuario): falla hasta la ceremonia"]
    fn mainnet_listo_para_lanzar() {
        let p = ChainParams::mainnet();
        let falta = quantic_consensus::lanzamiento::pendientes_lanzamiento(&p);
        assert!(falta.is_empty(), "mainnet: falta {falta:?}");
        assert!(check_launch(&p, true).is_ok());
    }

    /// Igual que [`mainnet_listo_para_lanzar`], para testnet.
    #[test]
    #[ignore = "PENDIENTE(usuario): falla hasta la ceremonia"]
    fn testnet_listo_para_lanzar() {
        let p = ChainParams::testnet();
        let falta = quantic_consensus::lanzamiento::pendientes_lanzamiento(&p);
        assert!(falta.is_empty(), "testnet: falta {falta:?}");
        assert!(check_launch(&p, true).is_ok());
    }
}
