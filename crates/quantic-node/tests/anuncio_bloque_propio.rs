//! Un bloque minado por el propio nodo (`generatetoaddress`, `submitauxblock`) se anuncia
//! enseguida: el bucle de sincronización se despierta cuando se publica la punta nueva, sin
//! esperar a su temporizador.
//!
//! Para no depender de tiempos ajustados, el temporizador del nodo que mina se pone en una hora:
//! sin el aviso, el bloque no saldría en toda la prueba. El plazo para que llegue (30 s) es
//! holgado y está muy lejos de esa hora.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    net::SocketAddr,
    path::Path,
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_chainstate::Chain;
use quantic_consensus::{ChainParams, emission::subsidy};
use quantic_node::{
    avisos::Avisos,
    sync::{self, SyncConfig},
};
use quantic_p2p::{
    banman::BanMan,
    connman::{ConnMan, ConnManConfig},
    peer::{LocalNonces, PeerContext, Timeouts, unix_now},
};
use quantic_primitives::Hash48;
use quantic_storage::MemoryStore;
use quantic_testkit::{
    coinbase,
    red::{Nodo, escuchar_libre},
};

const BLOQUES: u64 = 3;

fn cadena(to: Hash48) -> Chain {
    let p = ChainParams::regtest();
    let mut c = Chain::open(Arc::new(MemoryStore::default()), p.clone()).unwrap();
    let now = unix_now();
    for h in 1..=BLOQUES {
        let prev = c.tip().unwrap().id;
        let b = quantic_testkit::mine(
            &p,
            prev,
            now - BLOQUES + h,
            vec![coinbase(h, subsidy(h), to)],
        );
        c.process_block(&b, now).unwrap();
    }
    c
}

/// Nodo A en el proceso: P2P en 127.0.0.1 y el bucle de sincronización con un `tick` de una hora.
async fn nodo_a(c: Chain) -> (Arc<Mutex<Chain>>, Arc<Avisos>, Arc<ConnMan>, SocketAddr) {
    let chain = Arc::new(Mutex::new(c));
    let avisos = Avisos::new(&chain.lock());
    let l = escuchar_libre().await;
    let addr = l.local_addr().unwrap();
    let ctx = PeerContext {
        params: ChainParams::regtest(),
        height: Arc::new(AtomicU64::new(BLOQUES)),
        addr_from: SocketAddr::from(([127, 0, 0, 1], 0)),
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman: Arc::new(BanMan::in_memory()),
        timeouts: Timeouts::default(),
        services: quantic_p2p::peer::NODE_NETWORK,
    };
    let (tx, rx) = tokio::sync::mpsc::channel(4096);
    let cm = ConnMan::start(ctx, ConnManConfig::default(), tx);
    cm.listen(l);
    let (_, local) = tokio::sync::mpsc::channel(1);
    tokio::spawn(sync::run(
        sync::Shared {
            chain: chain.clone(),
            mempool: Arc::new(Mutex::new(quantic_mempool::Mempool::default())),
            connman: cm.clone(),
            compact: Default::default(),
            avisos: avisos.clone(),
        },
        rx,
        local,
        SyncConfig {
            tick: Duration::from_secs(3600),
            ..SyncConfig::default()
        },
        quantic_node::relay::RelayConfig::default(),
    ));
    (chain, avisos, cm, addr)
}

async fn esperar_punta(n: &Nodo, punta: &str, plazo: Duration, que: &str) {
    let inicio = Instant::now();
    while n.punta().await != punta {
        assert!(
            inicio.elapsed() < plazo,
            "{que}: B no llegó a {punta} en {plazo:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn un_bloque_propio_se_anuncia_sin_esperar_el_temporizador() {
    let to = Hash48([3; 48]);
    let (chain, avisos, _cm, addr) = nodo_a(cadena(to)).await;
    let punta = chain.lock().tip().unwrap().id.to_string();

    let dir = std::env::temp_dir().join(format!("quantic-anuncio-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = Path::new(env!("CARGO_BIN_EXE_quanticd"));
    let b = Nodo::arrancar_libre(bin, &dir, addr.port(), "").await;
    // La sincronización inicial la pide B y A contesta al recibir: no depende del temporizador.
    esperar_punta(
        &b,
        &punta,
        Duration::from_secs(60),
        "sincronización inicial",
    )
    .await;
    // Que pasen los mensajes del arranque de la conexión, para que ninguno despierte el bucle.
    tokio::time::sleep(Duration::from_secs(2)).await;

    // Lo mismo que hace `generatetoaddress`: conectar el bloque y publicar la punta.
    let nueva = {
        let mut c = chain.lock();
        let p = c.params().clone();
        let h = c.height() + 1;
        let prev = c.tip().unwrap().id;
        let blk = quantic_testkit::mine(&p, prev, unix_now(), vec![coinbase(h, subsidy(h), to)]);
        c.process_block(&blk, unix_now()).unwrap();
        let id = c.tip().unwrap().id;
        assert_eq!(id, quantic_crypto::ids::block_id(&blk.header));
        avisos.tip_changed(&c);
        id.to_string()
    };
    esperar_punta(&b, &nueva, Duration::from_secs(30), "bloque propio").await;
    drop(b);
    let _ = std::fs::remove_dir_all(&dir);
}
