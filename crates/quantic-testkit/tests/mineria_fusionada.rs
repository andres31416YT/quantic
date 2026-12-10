//! Minería fusionada por RPC (M0-8): `getauxblock` arma el trabajo, un "pool" lo mina como
//! haría con Bitcoin y `submitauxblock` lo entrega. Se usa la misma lógica que el RPC
//! (`quantic_node::auxblock`) sobre una cadena regtest real con tx híbridas.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::ChainParams;
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_node::{
    auxblock::{AuxTemplates, MAX_TEMPLATES},
    pool::{accept_ctx, update_mempool},
};
use quantic_p2p::peer::unix_now;
use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::{merge_mine, test_keys};
use quantic_wallet::builder::{commitment, sign_input};

fn setup() -> (Chain, Mempool, Vec<Transaction>) {
    let mut c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
    let to = commitment(&test_keys(0));
    let now = unix_now();
    let mut cbs = Vec::new();
    for i in 0..110u64 {
        let b = c
            .mine_regtest_block_with(to, Vec::new(), now - 1_000 + i)
            .unwrap();
        c.process_block(&b, now).unwrap();
        cbs.push(b.txs[0].clone());
    }
    (c, Mempool::default(), cbs)
}

/// Gasta la coinbase pagando la base + 7 quanta/vB de propina.
fn spend(c: &Chain, prev: &Transaction) -> Transaction {
    let alice = test_keys(0);
    let base = c.next_block_base_fee().unwrap();
    let out = prev.outputs[0].clone();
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
        outputs: vec![TxOut::pay(
            Amount(out.value.0 - 2_100 * (base + 7)),
            commitment(&alice),
        )],
        lock_time: 0,
        extensions: Vec::new(),
    };
    sign_input(&mut tx, 0, &[out], &alice).unwrap();
    tx
}

#[test]
fn getauxblock_minado_por_un_pool_y_submitauxblock_extiende_la_cadena() {
    let (mut c, mut mp, cbs) = setup();
    let tx = spend(&c, &cbs[0]);
    let txid = ids::txid(&tx);
    mp.accept(tx, c.state(), &accept_ctx(&c)).unwrap();
    let fee = mp.get(&txid).unwrap().fee;
    let base = c.next_block_base_fee().unwrap();
    let vsize = mp.get(&txid).unwrap().vsize;

    let pay = Hash48([7; 48]);
    let mut t = AuxTemplates::default();
    let w = t.create(&c, &mp, pay, unix_now()).unwrap();
    assert_eq!(w.height, 111);
    assert_eq!(w.tx_count, 2, "la coinbase y la tx de la mempool");
    // La coinbase cobra el subsidio y la propina (la base se quema).
    let sub = quantic_consensus::emission::subsidy(111);
    assert_eq!(w.coinbase_value, sub + fee - base * vsize);
    assert_eq!(&w.commitment[..8], b"QNTCBLK:");
    assert_eq!(&w.commitment[8..], &w.id.0[..]);

    let aux = merge_mine(&w.commitment, w.target);
    let id = t.submit(&mut c, &w.id, aux, unix_now()).unwrap();
    assert_eq!(c.tip().unwrap().id, id);
    assert_eq!(c.tip().unwrap().height, 111);
    let blk = c.block(&id).unwrap().unwrap();
    assert!(blk.aux_pow.is_some(), "se guarda con su AuxPoW");
    assert!(blk.txs.iter().any(|x| ids::txid(x) == txid));
    update_mempool(&mut c, &mut mp);
    assert!(mp.is_empty());
    assert!(t.is_empty(), "la plantilla usada se borra");
}

#[test]
fn pruebas_malas_se_rechazan_sin_tocar_la_cadena() {
    let (mut c, mp, _) = setup();
    let mut t = AuxTemplates::default();
    let w = t.create(&c, &mp, Hash48([7; 48]), unix_now()).unwrap();
    let tip = c.tip().unwrap().id;

    // Compromiso con otro id.
    let mut other = w.commitment.clone();
    other[10] ^= 1;
    let e = t
        .submit(&mut c, &w.id, merge_mine(&other, w.target), unix_now())
        .unwrap_err();
    assert!(e.contains("compromiso"), "{e}");

    // Compromiso dos veces en la coinbase.
    let twice = [w.commitment.clone(), w.commitment.clone()].concat();
    assert!(
        t.submit(&mut c, &w.id, merge_mine(&twice, w.target), unix_now())
            .is_err()
    );

    // Rama Merkle alterada.
    let mut aux = merge_mine(&w.commitment, w.target);
    aux.coinbase_branch[0].0[0] ^= 1;
    let e = t.submit(&mut c, &w.id, aux, unix_now()).unwrap_err();
    assert!(e.contains("Merkle"), "{e}");

    // Trabajo insuficiente: un encabezado que no llega al objetivo.
    let mut aux = merge_mine(&w.commitment, w.target);
    let target = ruint::aliases::U256::from_be_bytes(w.target);
    let mut n = 0u32;
    loop {
        aux.parent_header[76..80].copy_from_slice(&n.to_le_bytes());
        let h = quantic_crypto::hash::sha256d(&aux.parent_header);
        if !quantic_consensus::pow::meets_target(&h, target) {
            break;
        }
        n += 1;
    }
    let e = t.submit(&mut c, &w.id, aux, unix_now()).unwrap_err();
    assert!(e.contains("trabajo"), "{e}");

    // Id que nunca se entregó.
    let e = t
        .submit(
            &mut c,
            &Hash48([1; 48]),
            merge_mine(&w.commitment, w.target),
            unix_now(),
        )
        .unwrap_err();
    assert!(e.contains("desconocida"), "{e}");
    assert_eq!(c.tip().unwrap().id, tip, "la cadena no se movió");

    // La buena todavía sirve.
    t.submit(
        &mut c,
        &w.id,
        merge_mine(&w.commitment, w.target),
        unix_now(),
    )
    .unwrap();
}

#[test]
fn plantilla_de_otra_punta_es_obsoleta_y_se_guardan_como_mucho_64() {
    let (mut c, mp, _) = setup();
    let mut t = AuxTemplates::default();
    let old = t.create(&c, &mp, Hash48([7; 48]), unix_now()).unwrap();
    // Otro minero extiende la cadena antes.
    let b = c
        .mine_regtest_block_with(Hash48([8; 48]), Vec::new(), unix_now())
        .unwrap();
    c.process_block(&b, unix_now()).unwrap();
    let e = t
        .submit(
            &mut c,
            &old.id,
            merge_mine(&old.commitment, old.target),
            unix_now(),
        )
        .unwrap_err();
    assert!(e.contains("obsoleta"), "{e}");

    // Pedir trabajo otra vez descarta las de la punta vieja; el tope es 64.
    for i in 0..(MAX_TEMPLATES as u8 + 10) {
        t.create(&c, &mp, Hash48([i; 48]), unix_now()).unwrap();
    }
    assert_eq!(t.len(), MAX_TEMPLATES);
}
