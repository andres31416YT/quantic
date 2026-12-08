//! Apretón de manos P2P real sobre TCP en 127.0.0.1, con el transporte cifrado híbrido.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    net::SocketAddr,
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
};

use quantic_consensus::ChainParams;
use quantic_p2p::{
    banman::BanMan,
    inbound,
    limiter::HandshakeLimiter,
    message::{Message, PROTOCOL_VERSION},
    peer::{Link, LocalNonces, PeerContext, PeerEvent, Timeouts, run_peer, unix_now},
    transport::connect,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};

fn ctx(height: u64) -> Arc<PeerContext> {
    ctx_with(height, Arc::new(BanMan::in_memory()))
}

fn ctx_with(height: u64, banman: Arc<BanMan>) -> Arc<PeerContext> {
    Arc::new(PeerContext {
        params: ChainParams::regtest(),
        height: Arc::new(AtomicU64::new(height)),
        addr_from: SocketAddr::from(([127, 0, 0, 1], 0)),
        relay: true,
        nonces: Arc::new(LocalNonces::default()),
        banman,
        timeouts: Timeouts::default(),
        services: quantic_p2p::peer::NODE_NETWORK,
    })
}

/// Nodo que acepta entrantes con el mismo bucle que `quanticd`.
async fn listen_with(
    height: u64,
    banman: Arc<BanMan>,
    limiter: HandshakeLimiter,
) -> (SocketAddr, mpsc::Receiver<PeerEvent>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(inbound::serve(
        l,
        ctx_with(height, banman),
        limiter,
        Arc::new(inbound::AcceptAll),
        tx,
    ));
    (addr, rx)
}

async fn listen(height: u64) -> (SocketAddr, mpsc::Receiver<PeerEvent>) {
    listen_with(
        height,
        Arc::new(BanMan::in_memory()),
        HandshakeLimiter::new(100, 100),
    )
    .await
}

/// Un cliente intenta el apretón de manos; `true` si el servidor respondió.
async fn handshake_answered(addr: SocketAddr) -> bool {
    let s = TcpStream::connect(addr).await.unwrap();
    matches!(
        timeout(
            Duration::from_secs(10),
            connect(s, ChainParams::regtest().magic)
        )
        .await,
        Ok(Ok(_))
    )
}

async fn next(rx: &mut mpsc::Receiver<PeerEvent>) -> PeerEvent {
    timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("evento a tiempo")
        .expect("canal abierto")
}

#[tokio::test]
async fn dos_pares_llegan_a_listo() {
    let (a_addr, mut a_events) = listen(10).await;
    let (b_tx, mut b_events) = mpsc::channel(64);
    let s = TcpStream::connect(a_addr).await.unwrap();
    let link = Link {
        addr: a_addr,
        outbound: true,
        permit: None,
        close: Arc::new(tokio::sync::Notify::new()),
    };
    tokio::spawn(run_peer(s, link, ctx(20), b_tx));

    let PeerEvent::Ready { info, outbound, .. } = next(&mut a_events).await else {
        panic!("A no llegó a listo")
    };
    assert!(!outbound);
    assert_eq!(info.start_height, 20, "A ve la altura real de B");
    let PeerEvent::Ready {
        info,
        outbound,
        sender,
        ..
    } = next(&mut b_events).await
    else {
        panic!("B no llegó a listo")
    };
    assert!(outbound);
    assert_eq!(info.start_height, 10, "B ve la altura real de A");
    assert_eq!(info.version, PROTOCOL_VERSION);

    // Ya listos, un mensaje de B llega al nodo A.
    sender.send(Message::GetAddr).await.unwrap();
    let PeerEvent::Message(_, m) = next(&mut a_events).await else {
        panic!("A no recibió el mensaje")
    };
    assert_eq!(m, Message::GetAddr);
}

#[tokio::test]
async fn inv_antes_de_verack_desconecta() {
    let (a_addr, mut a_events) = listen(0).await;
    // Un par que habla el transporte cifrado real pero se salta el verack.
    let s = TcpStream::connect(a_addr).await.unwrap();
    let mut sess = connect(s, ChainParams::regtest().magic).await.unwrap();
    let version = Message::Version {
        version: PROTOCOL_VERSION,
        services: 1,
        height: 0,
        timestamp: 0,
        addr_from: SocketAddr::from(([127, 0, 0, 1], 0)),
        nonce: 0xdead_beef,
        relay: true,
    };
    sess.writer.send(&version.encode()).await.unwrap();
    sess.writer
        .send(&Message::Inv(Vec::new()).encode())
        .await
        .unwrap();

    let PeerEvent::Disconnected(_, why) = next(&mut a_events).await else {
        panic!("A debió desconectarlo sin pasar por listo")
    };
    assert!(why.contains("antes de verack"), "{why}");

    // Del lado del intruso: recibe el version y el verack de A, y luego la conexión se cierra.
    let mut got = Vec::new();
    loop {
        match timeout(Duration::from_secs(10), sess.reader.recv()).await {
            Ok(Ok(f)) => got.push(Message::decode(&f).unwrap()),
            Ok(Err(_)) => break,
            Err(_) => panic!("A no cerró la conexión"),
        }
    }
    assert!(matches!(got.first(), Some(Message::Version { .. })));
    assert!(!got.iter().any(|m| matches!(m, Message::Inv(_))));
}

#[tokio::test]
async fn ip_baneada_se_corta_antes_del_apreton() {
    let ban = Arc::new(BanMan::in_memory());
    let (addr, mut events) = listen_with(0, ban.clone(), HandshakeLimiter::new(100, 100)).await;
    assert!(handshake_answered(addr).await, "sin baneo responde");
    ban.ban("127.0.0.1".parse().unwrap(), unix_now());
    // El servidor cierra sin mandar su mitad del apretón (no gasta ML-KEM).
    assert!(!handshake_answered(addr).await);
    // Y no llega a crear una conexión: el único evento es el de la primera, que se cerró.
    let PeerEvent::Disconnected(..) = next(&mut events).await else {
        panic!()
    };
    assert!(
        timeout(Duration::from_millis(300), events.recv())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn tope_de_apretones_por_ip() {
    let (addr, _events) = listen_with(
        0,
        Arc::new(BanMan::in_memory()),
        HandshakeLimiter::new(100, 3),
    )
    .await;
    for i in 0..3 {
        assert!(handshake_answered(addr).await, "intento {i}");
    }
    assert!(
        !handshake_answered(addr).await,
        "el cuarto en el mismo minuto se corta"
    );
}
