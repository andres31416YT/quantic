//! Retransmisión de transacciones entre nodos reales (transporte híbrido, gestor de
//! conexiones, cadena y mempool) y mempool al día con la cadena.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    net::SocketAddr,
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_chainstate::Chain;
use quantic_consensus::{ChainParams, emission::subsidy};
use quantic_crypto::ids;
use quantic_mempool::{Mempool, MempoolError};
use quantic_node::{
    pool::{accept_ctx, update_mempool},
    relay::{RelayConfig, TxRelay},
    sync::{self, CompactStats, SyncConfig},
};
use quantic_p2p::{
    banman::BanMan,
    connman::{ConnMan, ConnManConfig},
    message::{InvKind, Message},
    peer::{Link, LocalNonces, PeerContext, PeerEvent, Timeouts, run_peer, unix_now},
};
use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, test_keys};
use quantic_wallet::{
    AccountKeys,
    builder::{commitment, sign_input},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

mod comun;
use comun::{SIN_DIRECCION, esperar_enlaces, registro};

struct Node {
    chain: Arc<Mutex<Chain>>,
    mempool: Arc<Mutex<Mempool>>,
    announce: mpsc::Sender<Hash48>,
    compact: Arc<CompactStats>,
    _cm: Arc<ConnMan>,
    addr: SocketAddr,
}

/// Medias de anuncio de la prueba de propagación: las de producción divididas por 4. Con las de
/// producción (2 s por salto saliente) la llegada a C tarda ~4 s de media, pero la cola de la
/// suma de dos exponenciales pasa de 10 s en ~5 % de las corridas: la prueba sería
/// intermitente. El código es el mismo; `retraso_de_anuncio_exponencial` comprueba la
/// distribución de producción.
fn fast_relay() -> RelayConfig {
    RelayConfig {
        announce_outbound: Duration::from_millis(500),
        announce_inbound: Duration::from_millis(1_250),
        ..RelayConfig::default()
    }
}

/// Nodo completo. `relay = false`: nodo solo de bloques (anuncia `relay = false`).
async fn node(connect: Vec<SocketAddr>, relay: bool, rcfg: RelayConfig) -> Node {
    let params = ChainParams::regtest();
    let chain = Arc::new(Mutex::new(
        Chain::open(Arc::new(MemoryStore::default()), params.clone()).unwrap(),
    ));
    let mempool = Arc::new(Mutex::new(Mempool::default()));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let ctx = PeerContext {
        params,
        height: Arc::new(AtomicU64::new(0)),
        addr_from: SIN_DIRECCION,
        relay,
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
    let (announce, local) = mpsc::channel(64);
    let compact = Arc::new(CompactStats::default());
    tokio::spawn(sync::run(
        sync::Shared {
            chain: chain.clone(),
            mempool: mempool.clone(),
            connman: cm.clone(),
            compact: compact.clone(),
            avisos: quantic_node::avisos::Avisos::new(&chain.lock()),
        },
        rx,
        local,
        SyncConfig::default(),
        rcfg,
    ));
    Node {
        chain,
        mempool,
        announce,
        compact,
        _cm: cm,
        addr,
    }
}

/// Mina `n` bloques a `to` con horas que terminan en "ahora". Devuelve las coinbase.
fn mine(c: &Arc<Mutex<Chain>>, n: u64, to: Hash48) -> Vec<Transaction> {
    let now = unix_now();
    let mut c = c.lock();
    let mut cbs = Vec::new();
    for i in 0..n {
        let b = c
            .mine_regtest_block_with(to, Vec::new(), now - (n - i))
            .unwrap();
        c.process_block(&b, now).unwrap();
        cbs.push(b.txs[0].clone());
    }
    cbs
}

fn height(c: &Arc<Mutex<Chain>>) -> u64 {
    c.lock().tip().map_or(0, |t| t.height)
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

/// Gasta la salida 0 de `prev` (pagada a `keys`) hacia `keys`, pagando base + 1 de propina.
fn spend(keys: &AccountKeys, prev: &Transaction, base: u64) -> Transaction {
    let out = prev.outputs[0].clone();
    let fee = 2_100 * (base + 1);
    let mut tx = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint {
                txid: ids::txid(prev),
                vout: 0,
            },
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(out.value.0 - fee), commitment(keys))],
        lock_time: 0,
        extensions: Vec::new(),
    };
    sign_input(&mut tx, 0, &[out], keys).unwrap();
    tx
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tx_cruza_tres_nodos_en_menos_de_10_s_y_no_llega_al_solo_bloques() {
    // A → B → C: cada uno abre la conexión hacia el siguiente. D es solo de bloques y se
    // conecta a A.
    let log = registro();
    let c = node(vec![], true, fast_relay()).await;
    let b = node(vec![c.addr], true, fast_relay()).await;
    let a = node(vec![b.addr], true, fast_relay()).await;
    let d = node(vec![a.addr], false, fast_relay()).await;
    for (n, x) in [("A", &a), ("B", &b), ("C", &c), ("D", &d)] {
        log.nodo(n, x.addr);
    }
    esperar_enlaces(&[
        ("A", &a._cm, 2),
        ("B", &b._cm, 2),
        ("C", &c._cm, 1),
        ("D", &d._cm, 1),
    ])
    .await;

    let alice = test_keys(0);
    let cbs = mine(&a.chain, 110, commitment(&alice));
    let all = [&a, &b, &c, &d];
    assert!(
        wait_for(Duration::from_secs(60), || all
            .iter()
            .all(|n| height(&n.chain) == 110))
        .await,
        "sincronizan los bloques"
    );

    let base = a.chain.lock().next_block_base_fee().unwrap();
    let tx = spend(&alice, &cbs[0], base);
    let w = ids::wtxid(&tx);
    {
        let chain = a.chain.lock();
        a.mempool
            .lock()
            .accept(tx, chain.state(), &accept_ctx(&chain))
            .unwrap();
    }
    a.announce.send(w).await.unwrap();
    let t0 = Instant::now();
    assert!(
        wait_for(Duration::from_secs(10), || c
            .mempool
            .lock()
            .contains_wtxid(&w))
        .await,
        "la tx no llegó a C en 10 s"
    );
    let took = t0.elapsed();
    assert!(b.mempool.lock().contains_wtxid(&w));
    // D tuvo de sobra para recibirla si alguien se la hubiera mandado.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        d.mempool.lock().is_empty(),
        "el nodo solo de bloques recibió la tx"
    );
    eprintln!("A → C en {took:?}");

    // Se mina en C: sale de todas las mempool.
    let id = {
        let mut ch = c.chain.lock();
        let txs = c.mempool.lock().select(1_000_000, base);
        assert_eq!(txs.len(), 1);
        let now = unix_now();
        let blk = ch
            .mine_regtest_block_with(Hash48([9; 48]), txs, now)
            .unwrap();
        ch.process_block(&blk, now).unwrap();
        ids::block_id(&blk.header)
    };
    assert!(
        wait_for(Duration::from_secs(30), || all.iter().all(|n| {
            n.chain.lock().tip().map(|t| t.id) == Some(id) && n.mempool.lock().is_empty()
        }))
        .await,
        "el bloque no vació las mempool"
    );
}

#[test]
fn reorg_devuelve_la_tx_a_la_mempool_y_entra_en_el_siguiente_bloque() {
    let params = ChainParams::regtest();
    let mut c = Chain::open(Arc::new(MemoryStore::default()), params.clone()).unwrap();
    let mut mp = Mempool::default();
    let alice = test_keys(0);
    let to = commitment(&alice);
    let now = unix_now();
    let mut t = now - 1_000;
    let mut cbs = Vec::new();
    for _ in 0..110 {
        t += 1;
        let b = c.mine_regtest_block_with(to, Vec::new(), t).unwrap();
        c.process_block(&b, now).unwrap();
        cbs.push(b.txs[0].clone());
    }
    update_mempool(&mut c, &mut mp);
    let fork_point = c.tip().unwrap().id;

    // Rama perdedora: un bloque con la tx.
    let base = c.next_block_base_fee().unwrap();
    let tx = spend(&alice, &cbs[0], base);
    let txid = ids::txid(&tx);
    mp.accept(tx, c.state(), &accept_ctx(&c)).unwrap();
    t += 1;
    let lose = c
        .mine_regtest_block_with(to, mp.select(1_000_000, base), t)
        .unwrap();
    assert_eq!(lose.txs.len(), 2);
    c.process_block(&lose, now).unwrap();
    update_mempool(&mut c, &mut mp);
    assert!(mp.is_empty(), "minada: sale de la mempool");

    // Rama ganadora: dos bloques vacíos desde el mismo padre.
    let mut prev = fork_point;
    for h in 111..=112 {
        t += 1;
        let blk = quantic_testkit::mine(
            &params,
            prev,
            t,
            vec![coinbase(h, subsidy(h), Hash48([7; 48]))],
        );
        prev = ids::block_id(&blk.header);
        c.process_block(&blk, now).unwrap();
    }
    assert_eq!(c.tip().unwrap().id, prev, "reorganizó");
    let back = update_mempool(&mut c, &mut mp);
    assert_eq!(back, 1);
    assert!(mp.get(&txid).is_some(), "volvió a la mempool");

    // Y entra en el siguiente bloque.
    let base = c.next_block_base_fee().unwrap();
    t += 1;
    let next = c
        .mine_regtest_block_with(to, mp.select(1_000_000, base), t)
        .unwrap();
    assert!(next.txs.iter().any(|x| ids::txid(x) == txid));
    c.process_block(&next, now).unwrap();
    assert_eq!(c.tip().unwrap().id, ids::block_id(&next.header));
    update_mempool(&mut c, &mut mp);
    assert!(mp.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inundacion_de_100000_anuncios_queda_acotada() {
    let log = registro();
    let n = node(vec![], true, RelayConfig::default()).await;
    log.nodo("N", n.addr);
    // Atacante: un par crudo que anuncia 100.000 wtxid inventados.
    let (ev_tx, mut ev_rx) = mpsc::channel(1024);
    let s = TcpStream::connect(n.addr).await.unwrap();
    let link = Link {
        addr: n.addr,
        outbound: true,
        permit: None,
        close: Arc::new(tokio::sync::Notify::new()),
    };
    let ctx = Arc::new(PeerContext {
        params: ChainParams::regtest(),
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
    for chunk in 0..2u32 {
        let items = (0..50_000u32)
            .map(|i| {
                let mut h = [0u8; 48];
                h[..4].copy_from_slice(&(chunk * 50_000 + i).to_le_bytes());
                h[4] = 0xAA;
                (InvKind::Tx, Hash48(h))
            })
            .collect();
        sender.send(Message::Inv(items)).await.unwrap();
    }
    // Cuenta lo que el nodo pide durante 5 s.
    let mut asked = 0usize;
    let until = Instant::now() + Duration::from_secs(5);
    while let Ok(Some(ev)) = tokio::time::timeout_at(until.into(), ev_rx.recv()).await {
        if let PeerEvent::Message(_, Message::GetData(v)) = ev {
            asked += v.len();
        }
    }
    let cfg = RelayConfig::default();
    assert_eq!(
        asked, cfg.max_in_flight,
        "pide como mucho max_in_flight hasta que respondan o venzan"
    );
    // El nodo sigue sano: no castigó (anunciar no es una falta) y la mempool sigue vacía.
    assert!(n.mempool.lock().is_empty());
    assert!(!sender.is_closed(), "anunciar de más no corta la conexión");
}

/// Gasta la salida 0 de `prev` hacia `keys` pagando `rate` quanta por vbyte en total (base +
/// propina). Las firmas híbridas tienen tamaño fijo: el vsize del borrador es el final.
fn spend_at(keys: &AccountKeys, prev: &Transaction, rate: u64) -> Transaction {
    let out = prev.outputs[0].clone();
    let build = |fee: u64| {
        let mut tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: ids::txid(prev),
                    vout: 0,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(Amount(out.value.0 - fee), commitment(keys))],
            lock_time: 0,
            extensions: Vec::new(),
        };
        sign_input(&mut tx, 0, std::slice::from_ref(&out), keys).unwrap();
        tx
    };
    let vsize = build(0).vsize() as u64;
    let tx = build(vsize * rate);
    assert_eq!(tx.vsize() as u64, vsize);
    tx
}

/// Padre que paga solo la base (propina 0: no entra solo) y un hijo con 50 quanta/vB de propina.
fn cpfp_pair(keys: &AccountKeys, coin: &Transaction, base: u64) -> (Transaction, Transaction) {
    let parent = spend_at(keys, coin, base);
    let child = spend_at(keys, &parent, base + 50);
    (parent, child)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cpfp_por_la_red_el_hijo_arrastra_al_padre_de_propina_baja() {
    // A → B, nodos reales con transporte cifrado.
    let log = registro();
    let b = node(vec![], true, fast_relay()).await;
    let a = node(vec![b.addr], true, fast_relay()).await;
    log.nodo("A", a.addr);
    log.nodo("B", b.addr);
    esperar_enlaces(&[("A", &a._cm, 1), ("B", &b._cm, 1)]).await;
    let alice = test_keys(0);
    let cbs = mine(&a.chain, 110, commitment(&alice));
    assert!(
        wait_for(Duration::from_secs(60), || height(&b.chain) == 110).await,
        "sincronizan los bloques"
    );

    let base = a.chain.lock().next_block_base_fee().unwrap();
    let (parent, child) = cpfp_pair(&alice, &cbs[0], base);
    let (pw, cw) = (ids::wtxid(&parent), ids::wtxid(&child));
    {
        let chain = a.chain.lock();
        let ctx = accept_ctx(&chain);
        let mut mp = a.mempool.lock();
        assert_eq!(
            mp.accept(parent.clone(), chain.state(), &ctx),
            Err(MempoolError::LowTip),
            "el padre solo no entra"
        );
        mp.accept_package(parent.clone(), child.clone(), chain.state(), &ctx)
            .unwrap();
    }
    a.announce.send(pw).await.unwrap();
    a.announce.send(cw).await.unwrap();
    assert!(
        wait_for(Duration::from_secs(15), || {
            let mp = b.mempool.lock();
            mp.contains_wtxid(&pw) && mp.contains_wtxid(&cw)
        })
        .await,
        "el paquete no llegó a B"
    );

    // B lo mina: el padre antes que el hijo.
    let txs = b.mempool.lock().select(1_000_000, base);
    let ids_sel: Vec<Hash48> = txs.iter().map(ids::txid).collect();
    assert_eq!(ids_sel, vec![ids::txid(&parent), ids::txid(&child)]);
    let id = {
        let mut ch = b.chain.lock();
        let now = unix_now();
        let blk = ch
            .mine_regtest_block_with(Hash48([9; 48]), txs, now)
            .unwrap();
        ch.process_block(&blk, now).unwrap();
        ids::block_id(&blk.header)
    };
    assert!(
        wait_for(Duration::from_secs(30), || [&a, &b].iter().all(|n| {
            n.chain.lock().tip().map(|t| t.id) == Some(id) && n.mempool.lock().is_empty()
        }))
        .await,
        "el bloque con el paquete no vació las mempool"
    );
}

#[test]
fn cpfp_por_retransmision_en_los_dos_ordenes_de_llegada() {
    let params = ChainParams::regtest();
    let mut c = Chain::open(Arc::new(MemoryStore::default()), params).unwrap();
    let alice = test_keys(0);
    let now = unix_now();
    let mut cbs = Vec::new();
    for i in 0..110u64 {
        let b = c
            .mine_regtest_block_with(commitment(&alice), Vec::new(), now - 1_000 + i)
            .unwrap();
        c.process_block(&b, now).unwrap();
        cbs.push(b.txs[0].clone());
    }
    let base = c.next_block_base_fee().unwrap();
    let (parent, child) = cpfp_pair(&alice, &cbs[0], base);
    let peer = SocketAddr::from(([10, 0, 0, 1], 8333));
    for child_first in [false, true] {
        let mut mp = Mempool::default();
        let mut r = TxRelay::new(RelayConfig::default());
        let t = Instant::now();
        r.on_ready(peer, true, true, t);
        let items = [
            (InvKind::Tx, ids::wtxid(&parent)),
            (InvKind::Tx, ids::wtxid(&child)),
        ];
        r.on_inv(peer, &items, &mp, t);
        let order = if child_first {
            [child.clone(), parent.clone()]
        } else {
            [parent.clone(), child.clone()]
        };
        for tx in order {
            let acts = r.on_tx(peer, tx, &c, &mut mp, t);
            assert!(acts.is_empty(), "nada que castigar: {child_first}");
        }
        assert!(
            mp.get(&ids::txid(&parent)).is_some() && mp.get(&ids::txid(&child)).is_some(),
            "el paquete entra (hijo primero: {child_first})"
        );
        assert_eq!(r.orphans(), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bloque_compacto_entre_nodos_con_la_mempool_y_con_getblocktxn() {
    let log = registro();
    let b = node(vec![], true, fast_relay()).await;
    let a = node(vec![b.addr], true, fast_relay()).await;
    log.nodo("A", a.addr);
    log.nodo("B", b.addr);
    esperar_enlaces(&[("A", &a._cm, 1), ("B", &b._cm, 1)]).await;
    let alice = test_keys(0);
    let cbs = mine(&a.chain, 110, commitment(&alice));
    assert!(
        wait_for(Duration::from_secs(60), || height(&b.chain) == 110).await,
        "sincronizan los bloques"
    );
    let stats = |n: &Node| {
        use std::sync::atomic::Ordering::Relaxed;
        (
            n.compact.from_mempool.load(Relaxed),
            n.compact.with_getblocktxn.load(Relaxed),
            n.compact.fallback.load(Relaxed),
        )
    };
    let before = stats(&b);

    // Bloque 1: B ya tiene la tx (llegó por retransmisión) y lo arma sin pedir nada.
    let base = a.chain.lock().next_block_base_fee().unwrap();
    let tx1 = spend(&alice, &cbs[0], base);
    let w1 = ids::wtxid(&tx1);
    {
        let chain = a.chain.lock();
        a.mempool
            .lock()
            .accept(tx1, chain.state(), &accept_ctx(&chain))
            .unwrap();
    }
    a.announce.send(w1).await.unwrap();
    assert!(
        wait_for(Duration::from_secs(15), || b
            .mempool
            .lock()
            .contains_wtxid(&w1))
        .await
    );
    let mine_pool = |n: &Node| {
        let mut ch = n.chain.lock();
        let base = ch.next_block_base_fee().unwrap();
        let txs = n.mempool.lock().select(1_000_000, base);
        let now = unix_now();
        let blk = ch
            .mine_regtest_block_with(Hash48([9; 48]), txs, now)
            .unwrap();
        ch.process_block(&blk, now).unwrap();
        (ids::block_id(&blk.header), blk.txs.len())
    };
    let (id1, n1) = mine_pool(&a);
    assert_eq!(n1, 2);
    assert!(
        wait_for(Duration::from_secs(30), || b
            .chain
            .lock()
            .tip()
            .map(|t| t.id)
            == Some(id1))
        .await,
        "B no recibió el bloque 1"
    );
    let s1 = stats(&b);
    assert_eq!(s1.0, before.0 + 1, "armado solo con la mempool: {s1:?}");
    assert_eq!(s1.2, before.2, "sin pedir el bloque completo");

    // Bloque 2: una tx que A nunca anunció; B la pide con getblocktxn.
    let base = a.chain.lock().next_block_base_fee().unwrap();
    let tx2 = spend(&alice, &cbs[1], base);
    {
        let chain = a.chain.lock();
        a.mempool
            .lock()
            .accept(tx2, chain.state(), &accept_ctx(&chain))
            .unwrap();
    }
    let (id2, n2) = mine_pool(&a);
    assert_eq!(n2, 2);
    assert!(
        wait_for(Duration::from_secs(30), || b
            .chain
            .lock()
            .tip()
            .map(|t| t.id)
            == Some(id2))
        .await,
        "B no recibió el bloque 2"
    );
    let s2 = stats(&b);
    assert_eq!(s2.1, s1.1 + 1, "completado con getblocktxn: {s2:?}");
    assert_eq!(s2.2, before.2, "sin pedir el bloque completo");
}
