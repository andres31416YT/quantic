//! Prueba de punta a punta: una coinbase paga a una dirección, madura, se gasta con firma
//! híbrida y el bloque se valida; luego se prueba que alterar una firma lo invalida.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use quantic_chainstate::ChainState;
use quantic_consensus::{
    ChainParams, UtxoView,
    emission::subsidy,
    validation::{BlockContext, check_block, check_header, connect_block},
};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::builder::{commitment, sign_input};

fn ctx<'a>(p: &'a ChainParams, height: u64, base_fee: u64) -> BlockContext<'a> {
    BlockContext {
        params: p,
        height,
        median_time_past: 0,
        now: 10_000_000,
        expected_bits: p.pow_limit_bits,
        base_fee,
        size_limits: (p.min_block_bytes, p.min_block_bytes),
        emergency: false,
        commits: None,
        mtp: None,
    }
}

#[test]
fn gasto_hibrido_de_punta_a_punta() {
    let p = ChainParams::regtest();
    let cs = ChainState::new(Arc::new(MemoryStore::default()));
    let alice = test_keys(0);
    let bob = test_keys(1);

    // Bloque 1: coinbase para Alice.
    let b1 = mine(
        &p,
        Hash48::ZERO,
        1_000,
        vec![coinbase(1, subsidy(1), commitment(&alice))],
    );
    let c = ctx(&p, 1, 1);
    check_header(&b1, &c).unwrap();
    check_block(&b1, &c).unwrap();
    let s = connect_block(&b1, &cs, &c).unwrap();
    cs.apply_block(&b1, 1, &s).unwrap();
    let cb_out = OutPoint {
        txid: ids::txid(&b1.txs[0]),
        vout: 0,
    };
    assert!(cs.coin(&cb_out).is_some());

    // Alice paga a Bob tras la maduración (altura 1 + 100).
    let h = 1 + p.coinbase_maturity;
    let spent = vec![cs.coin(&cb_out).unwrap().out];
    let mut tx = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: cb_out,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut {
            value: Amount(subsidy(1) - 100_000),
            commitment: commitment(&bob),
            reveal: None,
        }],
        lock_time: 0,
        extensions: Vec::new(),
    };
    sign_input(&mut tx, 0, &spent, &alice).unwrap();
    let base_fee = 10; // 100 000 quanta de tarifa cubren base 10/vB sobre ~1 750 vB
    let b2 = mine(
        &p,
        ids::block_id(&b1.header),
        2_000,
        vec![coinbase(h, subsidy(h), commitment(&alice)), tx.clone()],
    );
    let c2 = ctx(&p, h, base_fee);
    check_block(&b2, &c2).unwrap();
    let s2 = connect_block(&b2, &cs, &c2).unwrap();
    assert!(s2.burned > 0 && s2.tips > 0);

    // Alterar un bit de la firma ML-DSA invalida el bloque.
    let mut bad = tx;
    let sig = bad.inputs[0].witness.0.get_mut(2).unwrap();
    let last = sig.len() - 1;
    sig[last] ^= 1;
    let b3 = mine(
        &p,
        ids::block_id(&b1.header),
        2_000,
        vec![coinbase(h, subsidy(h), commitment(&alice)), bad],
    );
    assert!(connect_block(&b3, &cs, &c2).is_err());
}
