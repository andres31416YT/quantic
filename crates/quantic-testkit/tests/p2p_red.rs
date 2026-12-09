//! Red P2P real en 127.0.0.1 (regtest): descubrimiento de pares y cupos de entrantes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    net::SocketAddr,
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, Instant},
};

use quantic_consensus::ChainParams;
use quantic_p2p::{
    banman::BanMan,
    connman::{ConnMan, ConnManConfig, ConnType, Timing},
    peer::{LocalNonces, PeerContext, Timeouts},
};
use tokio::{net::TcpListener, sync::mpsc};

fn fast() -> Timing {
    Timing {
        tick: Duration::from_millis(50),
        feeler_interval: Duration::from_secs(3600),
        dump_interval: Duration::from_secs(3600),
        retry_base: Duration::from_secs(2),
        stale_tip: Duration::from_secs(3600),
        connect_timeout: Duration::from_secs(2),
        manual_retry: Duration::from_secs(1),
        ..Timing::default()
    }
}

/// Arranca un nodo P2P (sin cadena) y devuelve su gestor y su dirección.
async fn node(cfg: ConnManConfig) -> (Arc<ConnMan>, SocketAddr) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let ctx = PeerContext {
        params: ChainParams::regtest(),
        height: Arc::new(AtomicU64::new(0)),
        addr_from: addr,
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman: Arc::new(BanMan::in_memory()),
        timeouts: Timeouts::default(),
        services: quantic_p2p::peer::NODE_NETWORK,
    };
    let (tx, mut rx) = mpsc::channel(1024);
    // El "nodo" solo vacía los eventos.
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let cm = ConnMan::start(
        ctx,
        ConnManConfig {
            advertise: Some(addr),
            timing: fast(),
            ..cfg
        },
        tx,
    );
    cm.listen(l);
    (cm, addr)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trece_nodos_a_llega_a_12_salientes_conociendo_solo_a_b() {
    let (_b, b_addr) = node(ConnManConfig::default()).await;
    let mut others = Vec::new();
    for _ in 0..11 {
        others.push(
            node(ConnManConfig {
                seeds: vec![b_addr],
                ..ConnManConfig::default()
            })
            .await,
        );
    }
    // A solo conoce a B.
    let (a, a_addr) = node(ConnManConfig {
        seeds: vec![b_addr],
        ..ConnManConfig::default()
    })
    .await;

    let start = Instant::now();
    loop {
        let full = a.ready_count(ConnType::OutboundFull);
        let block = a.ready_count(ConnType::BlockRelay);
        if full == 10 && block == 2 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "A tiene {full} completas y {block} solo-bloques; conoce {} direcciones",
            a.known_addresses()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    eprintln!("A llegó a 12 salientes en {:?}", start.elapsed());
    // Nunca se conectó a sí mismo y las 12 salientes son a nodos distintos.
    let peers = a.peer_info();
    let outbound: Vec<_> = peers
        .iter()
        .filter(|p| p.ready && !p.inbound)
        .map(|p| p.addr.clone())
        .collect();
    assert!(!outbound.contains(&a_addr.to_string()));
    let mut uniq = outbound.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), outbound.len());
    // Las dos solo-bloques no son las mismas que las completas.
    assert_eq!(
        peers
            .iter()
            .filter(|p| p.connection_type == ConnType::BlockRelay)
            .count(),
        2
    );
    drop(others);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entrantes_llenas_rechazan_si_todas_estan_protegidas() {
    // Un nodo con lugar para 2 entrantes; con tan pocas, todas quedan protegidas por el
    // algoritmo de desalojo y la tercera se rechaza.
    let (srv, srv_addr) = node(ConnManConfig {
        max_inbound: 2,
        outbound_full: 10,
        ..ConnManConfig::default()
    })
    .await;
    let mut clients = Vec::new();
    for _ in 0..3 {
        clients.push(
            node(ConnManConfig {
                connect: vec![srv_addr],
                ..ConnManConfig::default()
            })
            .await,
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let inbound = srv.ready_count(ConnType::Inbound);
    assert_eq!(
        inbound,
        2,
        "el servidor tiene {inbound} entrantes: {:#?}\nclientes: {:#?}",
        srv.peer_info(),
        clients
            .iter()
            .map(|(c, _)| c.peer_info())
            .collect::<Vec<_>>()
    );
    let connected: usize = clients
        .iter()
        .map(|(c, _)| c.ready_count(ConnType::Manual))
        .sum();
    assert_eq!(connected, 2);
}
