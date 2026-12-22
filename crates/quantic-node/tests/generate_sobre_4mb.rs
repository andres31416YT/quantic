//! Regresión de #103 (`generatetoaddress`, solo regtest): con el límite de bloque por encima de
//! 4 MB armaba un bloque que pagaba el subsidio entero sin restar la penalización por tamaño (C8).
//! El propio nodo lo rechazaba, pero el RPC respondía con éxito y el id de ese bloque.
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
use quantic_crypto::ids;
use quantic_node::sync::{self, SyncConfig};
use quantic_p2p::{
    banman::BanMan,
    connman::{ConnMan, ConnManConfig},
    peer::{LocalNonces, PeerContext, Timeouts, unix_now},
};
use quantic_primitives::{
    Amount, Block, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_storage::MemoryStore;
use quantic_testkit::{
    coinbase,
    red::{Nodo, escuchar_libre},
    test_keys,
};
use quantic_wallet::builder::{commitment, sign_input};
use serde_json::json;

/// Bloques de la cadena: ya maduró la coinbase del 1, que paga [`MONEDAS`] salidas.
const BLOQUES: u64 = 101;
const MONEDAS: usize = 45;
/// Bytes de relleno de una coinbase grande.
const RELLENO: usize = 3_950_000;

/// Cadena válida con la mitad de los bloques de casi 4 MB (coinbase con salidas de valor mínimo:
/// no pagan tarifa), alternados con vacíos para que la tarifa base no suba. Devuelve también la
/// coinbase del bloque 1.
fn cadena(to: Hash48) -> (Chain, Transaction) {
    let p = ChainParams::regtest();
    let mut c = Chain::open(Arc::new(MemoryStore::default()), p.clone()).unwrap();
    let now = unix_now();
    let mut primera = None;
    for h in 1..=BLOQUES {
        let mut cb = coinbase(h, subsidy(h), to);
        if h % 2 == 1 {
            let nada = TxOut::pay(Amount(1), Hash48([7; 48]));
            let n = RELLENO / nada.to_bytes().len();
            let parte = (subsidy(h) - n as u64) / MONEDAS as u64;
            cb.outputs = vec![TxOut::pay(Amount(parte), to); MONEDAS];
            cb.outputs.resize(MONEDAS + n, nada);
        }
        let prev = c.tip().unwrap().id;
        let b: Block = quantic_testkit::mine(&p, prev, now - BLOQUES + h, vec![cb]);
        c.process_block(&b, now).unwrap();
        primera.get_or_insert_with(|| b.txs[0].clone());
    }
    (c, primera.unwrap())
}

/// Sirve `c` por P2P en 127.0.0.1.
async fn servir(c: Chain) -> (Arc<ConnMan>, SocketAddr) {
    let chain = Arc::new(Mutex::new(c));
    // El sistema elige el puerto al abrirlo: no hay hueco para que otro proceso lo tome.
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
            avisos: quantic_node::avisos::Avisos::new(&chain.lock()),
        },
        rx,
        local,
        SyncConfig::default(),
        quantic_node::relay::RelayConfig::default(),
    ));
    (cm, addr)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn generatetoaddress_mina_con_el_limite_sobre_4_mb() {
    let llaves = test_keys(0);
    let to = commitment(&llaves);
    let (c, cb) = cadena(to);
    let (duro, libre) = c.next_block_size_limits().unwrap();
    let base = c.next_block_base_fee().unwrap();
    assert!(libre == 4_000_000 && duro > 4_800_000, "{duro} {libre}");
    let punta = c.tip().unwrap().id.to_string();
    let (_cm, addr) = servir(c).await;

    let dir = std::env::temp_dir().join(format!("quantic-4mb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bin = Path::new(env!("CARGO_BIN_EXE_quanticd"));
    let n = Nodo::arrancar_libre(bin, &dir, addr.port(), "").await;
    // Son 200 MB de bloques: en una máquina lenta pasa del minuto que da `red::esperar`.
    let inicio = Instant::now();
    while n.punta().await != punta {
        assert!(inicio.elapsed() < Duration::from_secs(300), "no sincronizó");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // 45 tx de ~100 KB (una firma y muchas salidas): 4,5 MB con la propina mínima, 1 quanta/vB.
    let mut bytes = 0;
    for vout in 0..MONEDAS {
        let gastada = cb.outputs[vout].clone();
        let mut tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: ids::txid(&cb),
                    vout: vout as u32,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(Amount(1), to); 1_650],
            lock_time: 0,
            extensions: Vec::new(),
        };
        sign_input(&mut tx, 0, std::slice::from_ref(&gastada), &llaves).unwrap();
        let tarifa = tx.vsize() as u64 * (base + 1);
        tx.outputs[0].value = Amount(gastada.value.0 - tarifa - 1_649);
        sign_input(&mut tx, 0, &[gastada], &llaves).unwrap();
        bytes += tx.to_bytes().len();
        n.rpc(
            "sendrawtransaction",
            vec![json!(hex::encode(tx.to_bytes()))],
        )
        .await;
    }
    assert!(bytes as u64 > libre, "{bytes}");

    let dir_regtest = quantic_wallet::address::encode("rqt", &to).unwrap();
    let ids = n
        .rpc("generatetoaddress", vec![json!(1), json!(dir_regtest)])
        .await;
    let (tras, info) = (n.punta().await, n.rpc("getmempoolinfo", vec![]).await);
    drop(n);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        ids,
        json!([tras]),
        "el bloque devuelto no es la punta; mempool {info}, {bytes} B de tx, límite {duro}, zona \
         libre {libre}, tarifa base {base}"
    );
}
