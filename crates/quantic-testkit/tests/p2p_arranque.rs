//! Arranque sin pares: semillas DNS (resolvedor simulado) y lista fija de respaldo.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use quantic_consensus::ChainParams;
use quantic_p2p::{
    banman::BanMan,
    bootstrap::{DnsAnswer, ResolveFuture, SeedResolver},
    connman::{ConnMan, ConnManConfig, ConnType, Timing},
    peer::{LocalNonces, PeerContext, Timeouts},
};
use tokio::{net::TcpListener, sync::mpsc};

/// Resolvedor simulado: cuenta las consultas y responde lo configurado.
struct FakeDns {
    answer: Result<Vec<DnsAnswer>, String>,
    queries: AtomicUsize,
}

impl SeedResolver for FakeDns {
    fn resolve<'a>(&'a self, _host: &'a str) -> ResolveFuture<'a> {
        self.queries.fetch_add(1, Ordering::SeqCst);
        let a = self.answer.clone();
        Box::pin(async move { a })
    }
}

fn timing(fixed_delay: Duration) -> Timing {
    Timing {
        tick: Duration::from_millis(50),
        feeler_interval: Duration::from_secs(3600),
        dump_interval: Duration::from_secs(3600),
        retry_base: Duration::from_secs(2),
        stale_tip: Duration::from_secs(3600),
        connect_timeout: Duration::from_secs(2),
        manual_retry: Duration::from_secs(1),
        manual_retry_min: Duration::from_secs(1),
        dns_delay: Duration::from_secs(11),
        fixed_delay,
    }
}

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
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let cm = ConnMan::start(
        ctx,
        ConnManConfig {
            advertise: Some(addr),
            ..cfg
        },
        tx,
    );
    cm.listen(l);
    (cm, addr)
}

fn outbound(cm: &ConnMan) -> usize {
    cm.ready_count(ConnType::OutboundFull) + cm.ready_count(ConnType::BlockRelay)
}

async fn wait_outbound(cm: &ConnMan, limit: Duration) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if outbound(cm) > 0 {
            return Some(start.elapsed());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

fn local(secure: bool) -> Result<Vec<DnsAnswer>, String> {
    Ok(vec![DnsAnswer {
        ip: IpAddr::from([127, 0, 0, 1]),
        secure,
    }])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sin_libreta_consulta_dns_y_conecta() {
    let (_target, target) = node(ConnManConfig {
        timing: timing(Duration::from_secs(60)),
        ..ConnManConfig::default()
    })
    .await;
    let dns = Arc::new(FakeDns {
        answer: local(true),
        queries: AtomicUsize::new(0),
    });
    let (a, _) = node(ConnManConfig {
        dns_seeds: vec!["s1.prueba".into(), "s2.prueba".into(), "s3.prueba".into()],
        resolver: Some(dns.clone()),
        // Las semillas DNS dan IP; el puerto es el de la red (aquí, el del nodo de prueba).
        seed_port: target.port(),
        timing: timing(Duration::from_secs(60)),
        ..ConnManConfig::default()
    })
    .await;
    let t = wait_outbound(&a, Duration::from_secs(10)).await;
    assert!(t.is_some(), "no conectó con la dirección de la semilla DNS");
    assert_eq!(
        dns.queries.load(Ordering::SeqCst),
        3,
        "consulta todas las semillas"
    );
    // Ya con salientes, no se vuelven a consultar.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(dns.queries.load(Ordering::SeqCst), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dns_caido_usa_la_lista_fija_al_vencer_el_plazo() {
    let (_target, target) = node(ConnManConfig {
        timing: timing(Duration::from_secs(60)),
        ..ConnManConfig::default()
    })
    .await;
    let dns = Arc::new(FakeDns {
        answer: Err("SERVFAIL".into()),
        queries: AtomicUsize::new(0),
    });
    // Plazo de la lista fija acortado a 2 s (en la red real son 60 s).
    let delay = Duration::from_secs(2);
    let (a, _) = node(ConnManConfig {
        dns_seeds: vec!["caida.prueba".into()],
        resolver: Some(dns.clone()),
        fixed_seeds: vec![target],
        timing: timing(delay),
        ..ConnManConfig::default()
    })
    .await;
    let t = wait_outbound(&a, Duration::from_secs(15)).await;
    let Some(t) = t else {
        panic!("no usó la lista fija")
    };
    assert!(
        t >= delay - Duration::from_millis(200),
        "usó la lista fija antes de tiempo: {t:?}"
    );
    assert_eq!(dns.queries.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn respuesta_sin_dnssec_se_descarta() {
    let (_target, target) = node(ConnManConfig {
        timing: timing(Duration::from_secs(60)),
        ..ConnManConfig::default()
    })
    .await;
    let dns = Arc::new(FakeDns {
        answer: local(false),
        queries: AtomicUsize::new(0),
    });
    let (a, _) = node(ConnManConfig {
        dns_seeds: vec!["sin-firma.prueba".into()],
        resolver: Some(dns.clone()),
        seed_port: target.port(),
        timing: timing(Duration::from_secs(60)),
        ..ConnManConfig::default()
    })
    .await;
    assert_eq!(wait_outbound(&a, Duration::from_secs(2)).await, None);
    assert_eq!(dns.queries.load(Ordering::SeqCst), 1);
    assert_eq!(
        a.known_addresses(),
        0,
        "no guardó nada de la respuesta sin DNSSEC"
    );
}
