//! `mempool.dat`: reinicio con transacciones válidas e inválidas, archivo corrupto, truncado,
//! caducado, demasiado grande y de otra red. Nada del archivo se acepta sin revalidarlo.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{path::PathBuf, sync::Arc};

use quantic_chainstate::Chain;
use quantic_consensus::ChainParams;
use quantic_crypto::ids;
use quantic_mempool::{Mempool, persist};
use quantic_node::{
    mempool_file::{self, LoadError, MAX_FILE_AGE_SECS},
    pool::{accept_ctx, update_mempool},
};
use quantic_p2p::peer::unix_now;
use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::test_keys;
use quantic_wallet::{
    AccountKeys,
    builder::{commitment, sign_input},
};

/// Gasta la salida `vout` de `prev` hacia `to`, pagando base + 5 de propina por vbyte.
fn spend(keys: &AccountKeys, prev: &Transaction, vout: u32, to: Hash48, base: u64) -> Transaction {
    let out = prev.outputs[vout as usize].clone();
    let build = |fee: u64| {
        let mut tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: ids::txid(prev),
                    vout,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(Amount(out.value.0 - fee), to)],
            lock_time: 0,
            extensions: Vec::new(),
        };
        sign_input(&mut tx, 0, std::slice::from_ref(&out), keys).unwrap();
        tx
    };
    let vsize = build(0).vsize() as u64;
    build(vsize * (base + 5))
}

struct Escena {
    chain: Chain,
    cbs: Vec<Transaction>,
    t: u64,
    dir: PathBuf,
}

/// Cadena regtest con 110 bloques pagados a la llave 0 (10 coinbase maduras).
fn escena(nombre: &str) -> Escena {
    let mut chain = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
    let to = commitment(&test_keys(0));
    let now = unix_now();
    let mut t = now - 10_000;
    let mut cbs = Vec::new();
    for _ in 0..110 {
        t += 1;
        let b = chain.mine_regtest_block_with(to, Vec::new(), t).unwrap();
        chain.process_block(&b, now).unwrap();
        cbs.push(b.txs[0].clone());
    }
    chain.take_events();
    let dir = std::env::temp_dir().join(format!("qmpl-{nombre}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Escena { chain, cbs, t, dir }
}

fn magic() -> [u8; 4] {
    ChainParams::regtest().magic
}

#[test]
fn reinicio_recarga_las_validas_y_descarta_las_invalidas() {
    let mut e = escena("reinicio");
    let k = test_keys(0);
    let me = commitment(&k);
    let base = e.chain.next_block_base_fee().unwrap();
    let mut mp = Mempool::default();
    let ctx = accept_ctx(&e.chain);
    // A y su hijo C (sin confirmar), y B.
    let a = spend(&k, &e.cbs[0], 0, me, base);
    let c = spend(&k, &a, 0, me, base);
    let b = spend(&k, &e.cbs[1], 0, me, base);
    for tx in [a.clone(), c.clone(), b.clone()] {
        mp.accept(tx, e.chain.state(), &ctx).unwrap();
    }
    let (ida, idb, idc) = (ids::txid(&a), ids::txid(&b), ids::txid(&c));
    let entrada_a = mp.get(&ida).unwrap().height;

    // Apagado: se guarda.
    let path = mempool_file::path(&e.dir);
    mempool_file::save(&path, &mp, magic(), unix_now()).unwrap();
    let guardado = persist::decode(&std::fs::read(&path).unwrap(), magic()).unwrap();
    assert_eq!(guardado.txs.len(), 3);
    let pos = |id: Hash48| {
        guardado
            .txs
            .iter()
            .position(|(t, _)| ids::txid(t) == id)
            .unwrap()
    };
    assert!(pos(ida) < pos(idc), "el padre va antes que el hijo");

    // Mientras estaba apagado: otro bloque gasta la moneda de B de otra forma.
    let b2 = spend(&k, &e.cbs[1], 0, Hash48([9; 48]), base);
    e.t += 1;
    let blk = e.chain.mine_regtest_block_with(me, vec![b2], e.t).unwrap();
    e.chain.process_block(&blk, unix_now()).unwrap();
    e.chain.take_events();

    // Además, alguien mete en el archivo una tx con la firma alterada, una que gasta una
    // moneda que no existe y una coinbase inmadura gastada. El archivo sigue bien sumado: la
    // revalidación es lo que las descarta.
    let mut mala_firma = spend(&k, &e.cbs[2], 0, me, base);
    let w = &mut mala_firma.inputs[0].witness.0[2];
    w[10] ^= 0x01;
    let mut inexistente = spend(&k, &e.cbs[3], 0, me, base);
    inexistente.inputs[0].prevout.txid = Hash48([0x55; 48]);
    let inmadura = spend(&k, &blk.txs[0], 0, me, base);
    let mut txs = guardado.txs.clone();
    txs.extend([(mala_firma, 100), (inexistente, 100), (inmadura, 100)]);
    std::fs::write(&path, persist::encode(magic(), unix_now(), &txs)).unwrap();

    // Arranque: mempool nueva, recarga revalidada.
    let mut mp2 = Mempool::default();
    let s = mempool_file::load(&path, &e.chain, &mut mp2, unix_now(), 300 << 20)
        .unwrap()
        .unwrap();
    assert_eq!((s.read, s.accepted, s.expired), (6, 2, 0));
    assert!(mp2.get(&ida).is_some());
    assert!(mp2.get(&idc).is_some());
    assert!(
        mp2.get(&idb).is_none(),
        "su moneda ya se gastó en un bloque"
    );
    assert_eq!(mp2.len(), 2);
    assert_eq!(
        mp2.get(&ida).unwrap().height,
        entrada_a,
        "conserva su altura de entrada"
    );
    // Y lo recargado sigue el ciclo normal: entra en el siguiente bloque.
    update_mempool(&mut e.chain, &mut mp2);
    let base = e.chain.next_block_base_fee().unwrap();
    e.t += 1;
    let next = e
        .chain
        .mine_regtest_block_with(me, mp2.select(1_000_000, base), e.t)
        .unwrap();
    assert_eq!(next.txs.len(), 3);
    e.chain.process_block(&next, unix_now()).unwrap();
    update_mempool(&mut e.chain, &mut mp2);
    assert!(mp2.is_empty());
    std::fs::remove_dir_all(&e.dir).unwrap();
}

/// Se aplican los mismos límites que en vivo: con un tope de mempool más chico, no entra todo.
#[test]
fn recarga_respeta_el_tope_de_memoria() {
    let e = escena("tope");
    let k = test_keys(0);
    let me = commitment(&k);
    let base = e.chain.next_block_base_fee().unwrap();
    let mut mp = Mempool::default();
    let ctx = accept_ctx(&e.chain);
    for cb in &e.cbs[..5] {
        mp.accept(spend(&k, cb, 0, me, base), e.chain.state(), &ctx)
            .unwrap();
    }
    let una = mp.bytes() / 5;
    let path = mempool_file::path(&e.dir);
    mempool_file::save(&path, &mp, magic(), unix_now()).unwrap();
    let mut chica = Mempool::new(una * 2);
    let s = mempool_file::load(&path, &e.chain, &mut chica, unix_now(), 300 << 20)
        .unwrap()
        .unwrap();
    assert_eq!(s.read, 5);
    assert!(chica.len() <= 2, "quedaron {}", chica.len());
    assert!(chica.bytes() <= una * 2);
    std::fs::remove_dir_all(&e.dir).unwrap();
}

/// Archivo corrupto, truncado, de otra red, caducado o demasiado grande: se descarta entero y
/// la mempool queda vacía. Sin archivo: `None`.
#[test]
fn archivo_danado_se_descarta_entero() {
    let e = escena("danado");
    let k = test_keys(0);
    let me = commitment(&k);
    let base = e.chain.next_block_base_fee().unwrap();
    let mut mp = Mempool::default();
    let ctx = accept_ctx(&e.chain);
    for cb in &e.cbs[..3] {
        mp.accept(spend(&k, cb, 0, me, base), e.chain.state(), &ctx)
            .unwrap();
    }
    let path = mempool_file::path(&e.dir);
    let now = unix_now();
    let carga = |bytes: &[u8], max: u64| {
        std::fs::write(&path, bytes).unwrap();
        let mut m = Mempool::default();
        let r = mempool_file::load(&path, &e.chain, &mut m, now, max);
        (r, m.len())
    };
    mempool_file::save(&path, &mp, magic(), now).unwrap();
    let bueno = std::fs::read(&path).unwrap();
    let (r, n) = carga(&bueno, 300 << 20);
    assert_eq!(r.unwrap().unwrap().accepted, 3);
    assert_eq!(n, 3);

    // Un bit cambiado en medio de una tx.
    let mut corrupto = bueno.clone();
    let mitad = corrupto.len() / 2;
    corrupto[mitad] ^= 0x80;
    let (r, n) = carga(&corrupto, 300 << 20);
    assert!(matches!(r, Err(LoadError::Format(_))), "{r:?}");
    assert_eq!(n, 0);

    // Truncado a la mitad y sin la suma de control.
    for largo in [0, 10, mitad, bueno.len() - 1] {
        let (r, n) = carga(&bueno[..largo], 300 << 20);
        assert!(
            matches!(r, Err(LoadError::Format(_))),
            "largo {largo}: {r:?}"
        );
        assert_eq!(n, 0);
    }

    // De otra red (testnet), bien sumado.
    let otra = persist::encode(ChainParams::testnet().magic, now, &mp.snapshot());
    let (r, n) = carga(&otra, 300 << 20);
    assert!(matches!(r, Err(LoadError::Format(_))), "{r:?}");
    assert_eq!(n, 0);

    // Guardado hace más de 14 días, o en el futuro.
    for t in [now - MAX_FILE_AGE_SECS - 1, now + 3 * 3_600] {
        let viejo = persist::encode(magic(), t, &mp.snapshot());
        let (r, n) = carga(&viejo, 300 << 20);
        assert!(matches!(r, Err(LoadError::Stale { .. })), "{r:?}");
        assert_eq!(n, 0);
    }

    // Más grande de lo que puede ocupar la mempool configurada: ni se lee.
    let grande = vec![0u8; 17 * 1024 * 1024];
    let (r, n) = carga(&grande, 0);
    assert!(matches!(r, Err(LoadError::TooBig(..))), "{r:?}");
    assert_eq!(n, 0);

    // Sin archivo.
    std::fs::remove_file(&path).unwrap();
    let mut m = Mempool::default();
    assert!(
        mempool_file::load(&path, &e.chain, &mut m, now, 300 << 20)
            .unwrap()
            .is_none()
    );
    std::fs::remove_dir_all(&e.dir).unwrap();
}
