//! Bloques compactos (M0-3) con tx híbridas reales: armado con la mempool, `getblocktxn` para
//! lo que falta, choques de ids cortos y tamaño en la red.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::ChainParams;
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_node::{
    compact::{Partial, Reconstruct, build},
    pool::accept_ctx,
};
use quantic_p2p::message::Message;
use quantic_primitives::{
    Amount, Block, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_storage::MemoryStore;
use quantic_testkit::test_keys;
use quantic_wallet::builder::{commitment, sign_input};

/// Cadena con 130 bloques pagados a la llave 0, una mempool con `n` tx que gastan las
/// primeras coinbase y el bloque siguiente con todas ellas.
fn setup(n: usize) -> (Chain, Mempool, Block) {
    let mut c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
    let alice = test_keys(0);
    let to = commitment(&alice);
    let now = quantic_p2p::peer::unix_now();
    let mut cbs = Vec::new();
    for i in 0..130u64 {
        let b = c
            .mine_regtest_block_with(to, Vec::new(), now - 1_000 + i)
            .unwrap();
        c.process_block(&b, now).unwrap();
        cbs.push(b.txs[0].clone());
    }
    let base = c.next_block_base_fee().unwrap();
    let mut mp = Mempool::default();
    for cb in cbs.iter().take(n) {
        let out = cb.outputs[0].clone();
        let mut tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: ids::txid(cb),
                    vout: 0,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(
                Amount(out.value.0 - 2_100 * (base + 1)),
                commitment(&alice),
            )],
            lock_time: 0,
            extensions: Vec::new(),
        };
        sign_input(&mut tx, 0, &[out], &alice).unwrap();
        mp.accept(tx, c.state(), &accept_ctx(&c)).unwrap();
    }
    let b = c
        .mine_regtest_block_with(Hash48([9; 48]), mp.select(8_000_000, base), now)
        .unwrap();
    assert_eq!(b.txs.len(), n + 1);
    (c, mp, b)
}

fn done(r: Reconstruct) -> Block {
    match r {
        Reconstruct::Done(b) => *b,
        other => panic!("esperaba el bloque armado: {other:?}"),
    }
}

#[test]
fn con_toda_la_mempool_se_arma_sin_pedir_nada_y_ocupa_mucho_menos() {
    let (_c, mp, b) = setup(20);
    let cb = build(&b, 7);
    assert_eq!(cb.prefilled.len(), 1, "solo la coinbase va incluida");
    assert_eq!(cb.short_ids.len(), 20);
    assert_eq!(done(Partial::start(cb.clone(), &mp, &[])), b);

    // Por la red: ida y vuelta, y mucho más chico que el bloque.
    let m = Message::CmpctBlock(Box::new(cb));
    let wire = m.encode();
    assert_eq!(Message::decode(&wire).unwrap(), m);
    let mut full = Vec::new();
    b.encode(&mut full);
    eprintln!("bloque {} B, compacto {} B", full.len(), wire.len());
    assert!(wire.len() * 20 < full.len(), "menos del 5 %");
}

#[test]
fn lo_que_falta_se_pide_con_getblocktxn_y_se_completa() {
    let (c, _mp, b) = setup(6);
    // Una mempool con solo la mitad de las tx.
    let mut half = Mempool::default();
    let ctx = accept_ctx(&c);
    for (i, tx) in b.txs.iter().enumerate().skip(1) {
        if i % 2 == 0 {
            half.accept(tx.clone(), c.state(), &ctx).unwrap();
        }
    }
    let cb = build(&b, 11);
    let (p, idx) = match Partial::start(cb.clone(), &half, &[]) {
        Reconstruct::Missing(p, idx) => (p, idx),
        other => panic!("{other:?}"),
    };
    assert_eq!(idx, vec![1, 3, 5]);
    let txs: Vec<Transaction> = idx.iter().map(|i| b.txs[*i as usize].clone()).collect();
    assert_eq!(done(p.fill(txs.clone()).unwrap()), b);

    // Menos tx que las pedidas: falta del par.
    let Reconstruct::Missing(p, _) = Partial::start(cb.clone(), &half, &[]) else {
        unreachable!()
    };
    assert!(p.fill(txs[..2].to_vec()).is_none());

    // Tx equivocadas: las raíces no coinciden y se pide el bloque completo.
    let Reconstruct::Missing(p, _) = Partial::start(cb.clone(), &half, &[]) else {
        unreachable!()
    };
    let wrong = vec![b.txs[2].clone(), b.txs[1].clone(), b.txs[5].clone()];
    assert!(matches!(p.fill(wrong).unwrap(), Reconstruct::Collision(_)));

    // Las tx extra (huérfanas, por ejemplo) también sirven para armar.
    let extra: Vec<Transaction> = txs;
    assert_eq!(done(Partial::start(cb, &half, &extra)), b);
}

#[test]
fn ids_repetidos_obligan_a_pedir_el_bloque_completo() {
    let (_c, mp, b) = setup(3);
    let mut cb = build(&b, 3);
    cb.short_ids[1] = cb.short_ids[0];
    assert!(matches!(
        Partial::start(cb, &mp, &[]),
        Reconstruct::Collision(_)
    ));
}

#[test]
fn otro_nonce_da_otros_ids() {
    let (_c, _mp, b) = setup(2);
    assert_ne!(build(&b, 1).short_ids, build(&b, 2).short_ids);
}
