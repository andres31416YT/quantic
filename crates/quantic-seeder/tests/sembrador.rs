//! El sembrador solo da nodos vivos, como mucho 2 por grupo, y en una zona firmada: una
//! respuesta sin DNSSEC válido se descarta en el nodo.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
};

use hickory_proto::{dnssec::TrustAnchors, rr::LowerName};
use hickory_server::Server;
use parking_lot::Mutex;
use quantic_consensus::ChainParams;
use quantic_p2p::{
    addrman::ip_group,
    banman::BanMan,
    bootstrap::{SeedResolver, accept_answers},
    connman::{ConnMan, ConnManConfig},
    dns::HickorySeedResolver,
    peer::{LocalNonces, PeerContext, Timeouts, unix_now},
};
use quantic_seeder::{
    crawler::{self, ProbeTiming},
    db::{Rules, SeedDb},
    zone::{MAX_PER_GROUP, SeedHandler, TTL, ZoneInfo, ZoneKey, build_zone, select_answers},
};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::mpsc,
};

/// Pila de 8 MiB: los futuros de hickory con DNSSEC son grandes y en Windows la pila por
/// defecto de un hilo de prueba no alcanza (STATUS_STACK_OVERFLOW).
const STACK: usize = 8 * 1024 * 1024;

fn run<F: std::future::Future<Output = ()> + Send + 'static>(f: F) {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(STACK)
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(f)
        })
        .expect("hilo")
        .join()
        .expect("la prueba falló");
}

fn ctx(addr_from: SocketAddr) -> PeerContext {
    PeerContext {
        params: ChainParams::regtest(),
        height: Arc::new(AtomicU64::new(0)),
        addr_from,
        relay: false,
        nonces: Arc::new(LocalNonces::default()),
        banman: Arc::new(BanMan::in_memory()),
        timeouts: Timeouts::default(),
        services: quantic_p2p::peer::NODE_NETWORK,
    }
}

async fn live_node() -> (Arc<ConnMan>, SocketAddr) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let (tx, mut rx) = mpsc::channel(1024);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let cm = ConnMan::start(
        ctx(addr),
        ConnManConfig {
            advertise: Some(addr),
            ..ConnManConfig::default()
        },
        tx,
    );
    cm.listen(l);
    (cm, addr)
}

async fn dead_addr() -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap()
    // Al soltarse el listener, el puerto queda cerrado.
}

#[test]
fn solo_da_nodos_vivos() {
    run(async {
        let (_a, a) = live_node().await;
        let (_b, b) = live_node().await;
        let dead1 = dead_addr().await;
        let dead2 = dead_addr().await;
        let db = Arc::new(Mutex::new(SeedDb::new(Rules {
            port: None,
            allow_local: true,
        })));
        db.lock().add([a, b, dead1, dead2]);
        let seeder_ctx = Arc::new(ctx(SocketAddr::from(([0, 0, 0, 0], 0))));
        let crawl = tokio::spawn(crawler::run(
            db.clone(),
            seeder_ctx,
            8,
            ProbeTiming {
                handshake: Duration::from_secs(5),
                addr_wait: Duration::from_secs(1),
            },
        ));
        let mut ok = false;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let d = db.lock();
            let now = unix_now();
            if d.is_good(&a, now)
                && d.is_good(&b, now)
                && d.get(&dead1).is_some_and(|n| n.total > 0)
            {
                ok = true;
                break;
            }
        }
        crawl.abort();
        assert!(ok, "no sondeó todos los nodos a tiempo");
        let d = db.lock();
        let now = unix_now();
        assert!(!d.is_good(&dead1, now) && !d.is_good(&dead2, now));
        let good: Vec<SocketAddr> = [a, b, dead1, dead2]
            .into_iter()
            .filter(|x| d.is_good(x, now))
            .collect();
        assert_eq!(good, vec![a, b]);
    });
}

fn zone_info() -> ZoneInfo {
    ZoneInfo {
        origin: "seed.prueba.".parse().unwrap(),
        ns: "ns.prueba.".parse().unwrap(),
        mbox: "admin.prueba.".parse().unwrap(),
    }
}

/// Sirve la zona en 127.0.0.1 (UDP y TCP en el mismo puerto).
async fn serve(handler: SeedHandler) -> (Server<SeedHandler>, SocketAddr) {
    for _ in 0..20 {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = udp.local_addr().unwrap();
        if let Ok(tcp) = TcpListener::bind(addr).await {
            let mut s = Server::new(handler);
            s.register_socket(udp);
            s.register_listener(tcp, Duration::from_secs(5), 64);
            return (s, addr);
        }
    }
    panic!("sin puerto libre para UDP y TCP")
}

fn anchors_for(key: &ZoneKey) -> TrustAnchors {
    let mut t = TrustAnchors::empty();
    t.insert_with_name(
        &key.public_key().unwrap(),
        LowerName::from(zone_info().origin),
    );
    t
}

/// 200 nodos "buenos" amontonados en 4 /16 más 30 sueltos.
fn crowded() -> Vec<IpAddr> {
    let mut v: Vec<IpAddr> = (0..200u32)
        .map(|i| IpAddr::from([8, (i % 4) as u8, (i / 4) as u8, 1]))
        .collect();
    v.extend((0..30u8).map(|i| IpAddr::from([30 + i, 1, 1, 1])));
    v
}

#[test]
fn zona_firmada_valida_con_tope_por_grupo() {
    run(async {
        let key = ZoneKey::generate().unwrap();
        let info = zone_info();
        let handler = SeedHandler::new(info.origin.clone());
        let sel = select_answers(&crowded());
        handler.publish(build_zone(&info, 1, &sel, Some(&key)).unwrap());
        let (_server, addr) = serve(handler).await;

        let r = HickorySeedResolver::with_server(addr, Some(anchors_for(&key))).unwrap();
        let answers = r.resolve("seed.prueba.").await.unwrap();
        assert!(!answers.is_empty());
        assert!(answers.iter().all(|a| a.secure), "{answers:?}");
        let ips = accept_answers("seed.prueba.", &answers, true);
        assert!(ips.len() <= 25 && ips.len() == answers.len());
        let mut groups: HashMap<Vec<u8>, usize> = HashMap::new();
        for ip in &ips {
            *groups.entry(ip_group(*ip)).or_default() += 1;
        }
        assert!(groups.values().all(|&n| n <= MAX_PER_GROUP), "{groups:?}");

        // TTL de 60 s (consulta sin validar, para leer el registro tal cual).
        use hickory_resolver::{
            TokioResolver,
            config::{ConnectionConfig, NameServerConfig, ResolverConfig},
            net::runtime::TokioRuntimeProvider,
        };
        let mut udp = ConnectionConfig::udp();
        udp.port = addr.port();
        let mut ns = NameServerConfig::udp_and_tcp(addr.ip());
        ns.connections = vec![udp];
        let plain = TokioResolver::builder_with_config(
            ResolverConfig::from_name_servers(vec![ns]),
            TokioRuntimeProvider::default(),
        )
        .build()
        .unwrap();
        let l = plain.lookup_ip("seed.prueba.").await.unwrap();
        assert!(l.as_lookup().answers().iter().all(|r| r.ttl <= TTL));
    });
}

#[test]
fn sin_dnssec_valido_se_descarta() {
    run(async {
        let info = zone_info();
        let key = ZoneKey::generate().unwrap();
        let other = ZoneKey::generate().unwrap();
        let ips = vec![IpAddr::from([8, 8, 8, 8])];

        // Firmada con otra llave que la del ancla: no valida.
        let h = SeedHandler::new(info.origin.clone());
        h.publish(build_zone(&info, 1, &ips, Some(&other)).unwrap());
        let (_s1, a1) = serve(h).await;
        let r = HickorySeedResolver::with_server(a1, Some(anchors_for(&key))).unwrap();
        let got = r.resolve("seed.prueba.").await.unwrap_or_default();
        assert!(
            accept_answers("seed.prueba.", &got, true).is_empty(),
            "{got:?}"
        );

        // Sin firmar: tampoco.
        let h = SeedHandler::new(info.origin.clone());
        h.publish(build_zone(&info, 1, &ips, None).unwrap());
        let (_s2, a2) = serve(h).await;
        let r = HickorySeedResolver::with_server(a2, Some(anchors_for(&key))).unwrap();
        let got = r.resolve("seed.prueba.").await.unwrap_or_default();
        assert!(
            accept_answers("seed.prueba.", &got, true).is_empty(),
            "{got:?}"
        );
    });
}
