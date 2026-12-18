//! Checkpoints (M0-9) entre nodos reales: los 7 custodios firman con `quantic-ckp`, el
//! checkpoint entra en un nodo (como con `submitcheckpoint`), se difunde a sus pares y a los que
//! se conectan después, sobrevive a un reinicio, y uno falsificado castiga a quien lo manda.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    net::SocketAddr,
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_chainstate::Chain;
use quantic_ckp::{CustodianKey, combine};
use quantic_consensus::{ChainParams, checkpoint::Checkpoint};
use quantic_mempool::Mempool;
use quantic_node::{
    relay::RelayConfig,
    sync::{self, SyncConfig},
};
use quantic_p2p::{
    banman::BanMan,
    connman::{ConnMan, ConnManConfig},
    message::Message,
    peer::{Link, LocalNonces, PeerContext, PeerEvent, Timeouts, run_peer, unix_now},
};
use quantic_primitives::Hash48;
use quantic_storage::{KvStore, MemoryStore};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

/// Regtest con 7 custodios y umbral 5.
mod comun;
use comun::{SIN_DIRECCION, esperar_enlaces, registro};

fn ceremony() -> (ChainParams, Vec<CustodianKey>) {
    let keys: Vec<CustodianKey> = (0..7u8)
        .map(|i| CustodianKey::from_seed(&[i + 1; 128]))
        .collect();
    let mut p = ChainParams::regtest();
    p.checkpoint_signers = keys.iter().map(CustodianKey::public).collect();
    p.checkpoint_threshold = 5;
    (p, keys)
}

fn sign(p: &ChainParams, keys: &[CustodianKey], who: &[u8], h: u64, id: Hash48) -> Checkpoint {
    let sigs = who
        .iter()
        .map(|i| keys[*i as usize].sign(p, h, &id, *i).unwrap())
        .collect();
    combine(h, id, sigs).unwrap()
}

struct Node {
    chain: Arc<Mutex<Chain>>,
    _cm: Arc<ConnMan>,
    addr: SocketAddr,
}

async fn node(params: &ChainParams, connect: Vec<SocketAddr>) -> Node {
    let chain = Arc::new(Mutex::new(
        Chain::open(Arc::new(MemoryStore::default()), params.clone()).unwrap(),
    ));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let ctx = PeerContext {
        params: params.clone(),
        height: Arc::new(AtomicU64::new(0)),
        addr_from: SIN_DIRECCION,
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman: Arc::new(BanMan::in_memory()),
        timeouts: Timeouts::default(),
        services: quantic_p2p::peer::NODE_NETWORK,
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
            mempool: Arc::new(Mutex::new(Mempool::default())),
            connman: cm.clone(),
            compact: Default::default(),
            avisos: quantic_node::avisos::Avisos::new(&chain.lock()),
        },
        rx,
        local,
        SyncConfig::default(),
        RelayConfig::default(),
    ));
    Node {
        chain,
        _cm: cm,
        addr,
    }
}

async fn wait_for(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

fn mine(c: &Arc<Mutex<Chain>>, n: u64) {
    let now = unix_now();
    let mut c = c.lock();
    for i in 0..n {
        let b = c
            .mine_regtest_block_with(Hash48([1; 48]), Vec::new(), now - (n - i))
            .unwrap();
        c.process_block(&b, now).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn checkpoint_se_difunde_y_llega_a_quien_se_conecta_despues() {
    let log = registro();
    let (p, keys) = ceremony();
    let b = node(&p, vec![]).await;
    let a = node(&p, vec![b.addr]).await;
    log.nodo("A", a.addr);
    log.nodo("B", b.addr);
    esperar_enlaces(&[("A", &a._cm, 1), ("B", &b._cm, 1)]).await;
    mine(&a.chain, 40);
    assert!(
        wait_for(Duration::from_secs(60), || b.chain.lock().height() == 40).await,
        "sincronizan"
    );
    let id = a.chain.lock().hash_at(30).unwrap();
    let cp = sign(&p, &keys, &[0, 1, 2, 4, 6], 30, id);
    // Lo que hace `submitcheckpoint`.
    assert!(a.chain.lock().add_checkpoint(&cp, unix_now()).unwrap());
    assert!(
        wait_for(Duration::from_secs(15), || b
            .chain
            .lock()
            .has_checkpoint(30, &id))
        .await,
        "B no recibió el checkpoint"
    );
    assert_eq!(b.chain.lock().latest_checkpoint(), Some(cp.clone()));

    // C se conecta después a B y lo recibe igual.
    let c = node(&p, vec![b.addr]).await;
    log.nodo("C", c.addr);
    esperar_enlaces(&[("A", &a._cm, 1), ("B", &b._cm, 2), ("C", &c._cm, 1)]).await;
    assert!(
        wait_for(Duration::from_secs(15), || c
            .chain
            .lock()
            .has_checkpoint(30, &id))
        .await,
        "C no recibió el checkpoint al conectarse"
    );
    // Y con él puesto, C sincroniza la cadena que lo contiene.
    assert!(wait_for(Duration::from_secs(60), || c.chain.lock().height() == 40).await);
}

#[test]
fn checkpoint_firmado_sobrevive_al_reinicio() {
    let (p, keys) = ceremony();
    let store: Arc<dyn KvStore> = Arc::new(MemoryStore::default());
    let mut c = Chain::open(store.clone(), p.clone()).unwrap();
    let now = unix_now();
    for i in 0..35 {
        let b = c
            .mine_regtest_block_with(Hash48([1; 48]), Vec::new(), now - 100 + i)
            .unwrap();
        c.process_block(&b, now).unwrap();
    }
    let id = c.hash_at(30).unwrap();
    let cp = sign(&p, &keys, &[1, 2, 3, 4, 5], 30, id);
    assert!(c.add_checkpoint(&cp, now).unwrap());
    // Cuatro firmas no alcanzan.
    let weak = sign(&p, &keys, &[1, 2, 3, 4], 60, Hash48([2; 48]));
    assert!(!c.add_checkpoint(&weak, now).unwrap());
    drop(c);
    let c = Chain::open(store, p).unwrap();
    assert_eq!(c.latest_checkpoint(), Some(cp));
    assert_eq!(c.checkpoint_at(30), Some(id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn checkpoint_falsificado_castiga_y_no_se_guarda() {
    let log = registro();
    let (p, _) = ceremony();
    let n = node(&p, vec![]).await;
    log.nodo("N", n.addr);
    mine(&n.chain, 35);
    let id = n.chain.lock().hash_at(30).unwrap();
    // Cinco "custodios" con llaves que no son las de la red.
    let impostors: Vec<CustodianKey> = (0..7u8)
        .map(|i| CustodianKey::from_seed(&[i + 100; 128]))
        .collect();
    let forged = sign(&p, &impostors, &[0, 1, 2, 3, 4], 30, id);

    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let s = TcpStream::connect(n.addr).await.unwrap();
    let link = Link {
        addr: n.addr,
        outbound: true,
        permit: None,
        close: Arc::new(tokio::sync::Notify::new()),
    };
    let ctx = Arc::new(PeerContext {
        params: p.clone(),
        height: Arc::new(AtomicU64::new(0)),
        addr_from: SocketAddr::from(([127, 0, 0, 1], 0)),
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman: Arc::new(BanMan::in_memory()),
        timeouts: Timeouts::default(),
        services: quantic_p2p::peer::NODE_NETWORK,
    });
    tokio::spawn(run_peer(s, link, ctx, ev_tx));
    let sender = loop {
        match tokio::time::timeout(Duration::from_secs(10), ev_rx.recv())
            .await
            .unwrap()
            .unwrap()
        {
            PeerEvent::Ready { sender, .. } => break sender,
            _ => continue,
        }
    };
    sender
        .send(Message::Checkpoint(Box::new(forged)))
        .await
        .unwrap();
    let closed = async {
        loop {
            match ev_rx.recv().await {
                None | Some(PeerEvent::Disconnected(..)) => return true,
                _ => {}
            }
        }
    };
    assert!(
        tokio::time::timeout(Duration::from_secs(10), closed)
            .await
            .unwrap_or(false),
        "el nodo no cortó al que mandó el checkpoint falso"
    );
    assert!(n.chain.lock().latest_checkpoint().is_none());
    assert!(!n.chain.lock().has_checkpoint(30, &id));
}
