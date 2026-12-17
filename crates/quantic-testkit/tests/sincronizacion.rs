//! Sincronización entre nodos reales (transporte híbrido, gestor de conexiones, cadena):
//! 2.500 bloques, difusión de un bloque nuevo, reorganización, presincronización y poda.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    net::SocketAddr,
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_chainstate::Chain;
use quantic_consensus::ChainParams;
use quantic_node::sync::{self, SyncConfig};
use quantic_p2p::{
    banman::BanMan,
    connman::{ConnMan, ConnManConfig},
    peer::{LocalNonces, PeerContext, Timeouts, unix_now},
};
use quantic_primitives::Hash48;
use quantic_storage::MemoryStore;
use ruint::aliases::U256;
use tokio::{net::TcpListener, sync::mpsc};

mod comun;
use comun::{SIN_DIRECCION, esperar_enlaces, registro};

struct Node {
    chain: Arc<Mutex<Chain>>,
    _cm: Arc<ConnMan>,
    addr: SocketAddr,
}

async fn node(params: ChainParams, connect: Vec<SocketAddr>) -> Node {
    node_with(params, connect, 0).await
}

/// `prune_bytes` > 0: nodo podado que se anuncia `NODE_NETWORK_LIMITED`.
async fn node_with(params: ChainParams, connect: Vec<SocketAddr>, prune_bytes: u64) -> Node {
    let chain = Arc::new(Mutex::new(
        Chain::open(Arc::new(MemoryStore::default()), params.clone()).unwrap(),
    ));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let ctx = PeerContext {
        params,
        height: Arc::new(AtomicU64::new(0)),
        addr_from: SIN_DIRECCION,
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman: Arc::new(BanMan::in_memory()),
        timeouts: Timeouts::default(),
        services: if prune_bytes > 0 {
            quantic_p2p::peer::NODE_NETWORK_LIMITED
        } else {
            quantic_p2p::peer::NODE_NETWORK
        },
    };
    let (tx, rx) = mpsc::channel(4096);
    let cm = ConnMan::start(
        ctx,
        ConnManConfig {
            connect,
            advertise: None,
            ..ConnManConfig::default()
        },
        tx,
    );
    cm.listen(l);
    let (_announce, local) = mpsc::channel(1);
    tokio::spawn(sync::run(
        sync::Shared {
            chain: chain.clone(),
            mempool: Arc::new(Mutex::new(quantic_mempool::Mempool::default())),
            connman: cm.clone(),
            compact: Default::default(),
            avisos: quantic_node::avisos::Avisos::new(&chain.lock()),
        },
        rx,
        local,
        SyncConfig {
            prune_bytes,
            ..SyncConfig::default()
        },
        quantic_node::relay::RelayConfig::default(),
    ));
    Node {
        chain,
        _cm: cm,
        addr,
    }
}

/// Mina `n` bloques sobre la punta, con horas que terminan en "ahora" (así no queda en IBD).
fn mine(c: &Arc<Mutex<Chain>>, n: u64, pay: u8) {
    let now = unix_now();
    let mut c = c.lock();
    for i in 0..n {
        let t = now - (n - i);
        let b = c.mine_regtest_block(Hash48([pay; 48]), t).unwrap();
        c.process_block(&b, now).unwrap();
    }
}

fn tip(c: &Arc<Mutex<Chain>>) -> (u64, Hash48) {
    let c = c.lock();
    let t = c.tip().unwrap();
    (t.height, t.id)
}

async fn wait_for(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sincroniza_2500_bloques_y_recibe_el_siguiente() {
    let log = registro();
    let a = node(ChainParams::regtest(), vec![]).await;
    mine(&a.chain, 2_500, 1);
    let target = tip(&a.chain);
    let b = node(ChainParams::regtest(), vec![a.addr]).await;
    log.nodo("A", a.addr);
    log.nodo("B", b.addr);
    let ok = wait_for(Duration::from_secs(90), || tip(&b.chain) == target).await;
    assert!(ok, "B quedó en {:?}, A en {:?}", tip(&b.chain), target);
    assert_eq!(b.chain.lock().index().len(), 2_501);

    // Un bloque nuevo en A llega a B por anuncio (headers), sin pedirlo B.
    esperar_enlaces(&[("A", &a._cm, 1), ("B", &b._cm, 1)]).await;
    mine(&a.chain, 1, 1);
    let next = tip(&a.chain);
    let ok = wait_for(Duration::from_secs(20), || tip(&b.chain) == next).await;
    assert!(ok, "B no recibió el bloque nuevo");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reorganiza_hacia_la_rama_con_mas_trabajo() {
    let log = registro();
    let a = node(ChainParams::regtest(), vec![]).await;
    mine(&a.chain, 12, 1);
    let a_tip = tip(&a.chain);
    // B tiene su propia rama de 5 y después conoce a A (rama de 12; 5 ≤ 20, vista a tiempo).
    let b = node(ChainParams::regtest(), vec![]).await;
    mine(&b.chain, 5, 2);
    let b_old = tip(&b.chain);
    log.nodo("A", a.addr);
    log.nodo("B", b.addr);
    b._cm.add_node(a.addr, "add").unwrap();
    let ok = wait_for(Duration::from_secs(30), || tip(&b.chain) == a_tip).await;
    assert!(ok, "B quedó en {:?}", tip(&b.chain));
    let c = b.chain.lock();
    assert!(!c.index().is_active(&b_old.1), "la rama vieja quedó fuera");
    assert!(c.safe_mode().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn presincroniza_antes_de_guardar() {
    let log = registro();
    let a = node(ChainParams::regtest(), vec![]).await;
    mine(&a.chain, 2_100, 1);
    let target = tip(&a.chain);
    let work = a.chain.lock().tip().unwrap().chainwork;

    // Exige más trabajo del que tiene A: B no guarda ni un encabezado.
    let mut hard = ChainParams::regtest();
    hard.min_chainwork = work + U256::from(1_000u32);
    let b = node(hard, vec![a.addr]).await;
    log.nodo("A", a.addr);
    log.nodo("B", b.addr);
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        b.chain.lock().index().len(),
        1,
        "guardó encabezados de poco trabajo"
    );

    // Exige casi todo el trabajo de A: presincroniza, redescarga y sincroniza.
    let mut ok_params = ChainParams::regtest();
    ok_params.min_chainwork = work - U256::from(100u32);
    let c = node(ok_params, vec![a.addr]).await;
    log.nodo("C", c.addr);
    let ok = wait_for(Duration::from_secs(90), || tip(&c.chain) == target).await;
    assert!(ok, "C quedó en {:?}", tip(&c.chain));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rama_de_mas_de_20_lleva_a_modo_seguro() {
    let log = registro();
    let a = node(ChainParams::regtest(), vec![]).await;
    mine(&a.chain, 25, 1);
    let a_tip = tip(&a.chain);
    let b = node(ChainParams::regtest(), vec![]).await;
    mine(&b.chain, 30, 2);
    log.nodo("A", a.addr);
    log.nodo("B", b.addr);
    a._cm.add_node(b.addr, "add").unwrap();
    let ok = wait_for(Duration::from_secs(30), || {
        a.chain.lock().safe_mode().is_some()
    })
    .await;
    let c = a.chain.lock();
    assert!(
        ok,
        "A no entró en modo seguro; índice {} entradas",
        c.index().len()
    );
    assert_eq!(c.tip().unwrap().id, a_tip.1, "A deshizo más de 20 bloques");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nodo_podado_sincroniza_borra_lo_viejo_y_se_anuncia_limitado() {
    use quantic_chainstate::chain::MIN_BLOCKS_TO_KEEP;
    let log = registro();
    let n = MIN_BLOCKS_TO_KEEP + 60;
    let a = node(ChainParams::regtest(), vec![]).await;
    mine(&a.chain, n, 1);
    let target = tip(&a.chain);
    // Objetivo de 1 byte: borra todo lo que puede, nunca los últimos 1.440.
    let p = node_with(ChainParams::regtest(), vec![a.addr], 1).await;
    log.nodo("A", a.addr);
    log.nodo("P", p.addr);
    let ok = wait_for(Duration::from_secs(120), || {
        tip(&p.chain) == target && p.chain.lock().prune_height().unwrap() == 60
    })
    .await;
    assert!(
        ok,
        "P quedó en {:?} con poda hasta {}",
        tip(&p.chain),
        p.chain.lock().prune_height().unwrap()
    );
    {
        let c = p.chain.lock();
        let old = c.hash_at(60).unwrap();
        let kept = c.hash_at(61).unwrap();
        assert!(c.block(&old).unwrap().is_none());
        assert!(c.block(&kept).unwrap().is_some());
    }
    // A ve a P como podado.
    let peers = a._cm.peer_info();
    assert!(
        peers
            .iter()
            .any(|s| s.services == Some(quantic_p2p::peer::NODE_NETWORK_LIMITED)),
        "{peers:?}"
    );
    // Un bloque nuevo llega igual y la poda avanza con él.
    esperar_enlaces(&[("A", &a._cm, 1), ("P", &p._cm, 1)]).await;
    mine(&a.chain, 1, 1);
    let next = tip(&a.chain);
    let ok = wait_for(Duration::from_secs(20), || {
        tip(&p.chain) == next && p.chain.lock().prune_height().unwrap() == 61
    })
    .await;
    assert!(ok, "P no siguió la punta o no podó el bloque 61");
}
