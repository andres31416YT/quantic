//! Tarifa base (C10, issue #19) sobre la cadena real: bloques de 4 MB llenos de tx híbridas
//! reales la suben cada bloque, bloques vacíos la devuelven al mínimo, y un bloque que paga
//! un quanta menos que la base se rechaza con `FeeBelowBase`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{
    BlockError, ChainParams,
    emission::subsidy,
    fees::MIN_BASE_FEE,
    genesis::REGTEST_GENESIS_TIME,
    validation::{BlockContext, connect_block},
};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::test_keys;
use quantic_wallet::{
    AccountKeys,
    builder::{commitment, sign_input},
};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;
/// vsize de una tx 1 entrada → 1 salida, con margen (medida: 1.965).
const VSIZE_1X1: u64 = 1_970;
/// Valor de cada moneda que deja `setup` (una coinbase dividida en 1.100, con su tarifa).
const COIN_VALUE: u64 = (6 * 100_000_000 - 200_000 * 2) / 1_100;

struct Coin {
    outpoint: OutPoint,
    out: TxOut,
}

fn spend(keys: &AccountKeys, coins: &[Coin], outputs: Vec<TxOut>) -> Transaction {
    let mut tx = Transaction {
        version: 1,
        inputs: coins
            .iter()
            .map(|c| TxIn {
                prevout: c.outpoint,
                sequence: u32::MAX,
                witness: Witness::default(),
            })
            .collect(),
        outputs,
        lock_time: 0,
        extensions: Vec::new(),
    };
    let spent: Vec<TxOut> = coins.iter().map(|c| c.out.clone()).collect();
    for i in 0..coins.len() {
        sign_input(&mut tx, i, &spent, keys).unwrap();
    }
    tx
}

fn coins_of(tx: &Transaction) -> Vec<Coin> {
    let txid = ids::txid(tx);
    tx.outputs
        .iter()
        .enumerate()
        .map(|(i, o)| Coin {
            outpoint: OutPoint {
                txid,
                vout: i as u32,
            },
            out: o.clone(),
        })
        .collect()
}

fn mine(c: &mut Chain, to: Hash48, txs: Vec<Transaction>, t: &mut u64) -> Hash48 {
    *t += 1;
    let b = c.mine_regtest_block_with(to, txs, *t).unwrap();
    let id = ids::block_id(&b.header);
    let a = c.process_block(&b, NOW).unwrap();
    assert!(a.failed.is_empty(), "bloque inválido");
    assert_eq!(c.tip().unwrap().id, id);
    id
}

/// Cadena con 110 bloques y ~11.000 monedas de ~545.000 quanta listas para gastar.
fn setup() -> (Chain, AccountKeys, Vec<Coin>, u64) {
    let mut c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
    let alice = test_keys(0);
    let to = commitment(&alice);
    let mut t = REGTEST_GENESIS_TIME;
    let mut cbs = Vec::new();
    for _ in 0..110 {
        let id = mine(&mut c, to, Vec::new(), &mut t);
        cbs.push(c.block(&id).unwrap().unwrap().txs[0].clone());
    }
    // Divide 10 coinbases maduras en 1.100 salidas cada una.
    let base = c.next_block_base_fee().unwrap();
    let mut splits = Vec::new();
    for cb in &cbs[..10] {
        let coin = &coins_of(cb)[0];
        assert_eq!(base, MIN_BASE_FEE);
        assert_eq!(
            subsidy(1),
            6 * 100_000_000,
            "COIN_VALUE supone 6 QTIC de subsidio"
        );
        let each = COIN_VALUE;
        let outs = (0..1_100)
            .map(|_| TxOut {
                value: Amount(each),
                commitment: to,
                reveal: None,
            })
            .collect();
        splits.push(spend(
            &alice,
            &[Coin {
                outpoint: coin.outpoint,
                out: coin.out.clone(),
            }],
            outs,
        ));
    }
    let coins = splits.iter().flat_map(coins_of).collect();
    mine(&mut c, to, splits, &mut t);
    (c, alice, coins, t)
}

/// Llena un bloque hasta el límite duro con tx 1→1 que pagan base + 1 de propina.
fn full_block(c: &Chain, keys: &AccountKeys, coins: &mut Vec<Coin>) -> Vec<Transaction> {
    let base = c.next_block_base_fee().unwrap();
    let limit = c.next_block_size_limits().unwrap().0;
    let to = commitment(keys);
    let mut txs = Vec::new();
    let mut bytes = 1_000; // encabezado, coinbase y contadores
    while let Some(coin) = coins.pop() {
        let fee = VSIZE_1X1 * (base + 1);
        let tx = spend(
            keys,
            &[coin],
            vec![TxOut {
                value: Amount(COIN_VALUE - fee),
                commitment: to,
                reveal: None,
            }],
        );
        let len = tx.to_bytes().len() as u64;
        if bytes + len > limit {
            break;
        }
        bytes += len;
        txs.push(tx);
    }
    txs
}

#[test]
fn bloques_llenos_suben_la_base_y_vacios_la_bajan_al_minimo() {
    let (mut c, alice, mut coins, mut t) = setup();
    let to = commitment(&alice);
    let mut base = c.next_block_base_fee().unwrap();
    assert_eq!(base, MIN_BASE_FEE);
    for i in 0..20 {
        let txs = full_block(&c, &alice, &mut coins);
        assert!(txs.len() > 500, "bloque {i} con solo {} tx", txs.len());
        let id = mine(&mut c, to, txs, &mut t);
        let size = c.entry(&id).unwrap().size;
        assert!(size > 3_990_000 && size <= 4_000_000, "tamaño {size}");
        let next = c.next_block_base_fee().unwrap();
        assert!(
            next > base,
            "bloque {i}: la base no subió ({base} → {next})"
        );
        base = next;
    }
    for i in 0..20 {
        mine(&mut c, to, Vec::new(), &mut t);
        let next = c.next_block_base_fee().unwrap();
        assert!(
            next < base || next == MIN_BASE_FEE,
            "vacío {i}: {base} → {next}"
        );
        assert!(next >= MIN_BASE_FEE);
        base = next;
    }
    assert_eq!(
        base, MIN_BASE_FEE,
        "20 bloques vacíos no la devolvieron al mínimo"
    );
}

#[test]
fn pagar_un_quanta_menos_que_la_base_se_rechaza() {
    let (mut c, alice, mut coins, mut t) = setup();
    let to = commitment(&alice);
    // Sube la base por encima del mínimo con 3 bloques llenos.
    for _ in 0..3 {
        let txs = full_block(&c, &alice, &mut coins);
        mine(&mut c, to, txs, &mut t);
    }
    let base = c.next_block_base_fee().unwrap();
    assert!(base > MIN_BASE_FEE);
    let coin = coins.pop().unwrap();
    let value_in = coin.out.value.0;
    let make = |fee: u64| {
        spend(
            &alice,
            &[Coin {
                outpoint: coin.outpoint,
                out: coin.out.clone(),
            }],
            vec![TxOut {
                value: Amount(value_in - fee),
                commitment: to,
                reveal: None,
            }],
        )
    };
    let vsize = make(0).vsize() as u64;
    let short = make(vsize * base - 1);
    let exact = make(vsize * base);
    assert_eq!(short.vsize() as u64, vsize);

    let d_limits = c.next_block_size_limits().unwrap();
    let height = c.height() + 1;
    let ctx = |b| BlockContext {
        params: c.params(),
        height,
        median_time_past: 0,
        now: NOW,
        expected_bits: c.params().pow_limit_bits,
        base_fee: b,
        size_limits: d_limits,
        emergency: false,
        commits: None,
        mtp: None,
    };
    let bad = c.mine_regtest_block_with(to, vec![short], t + 1).unwrap();
    assert_eq!(
        connect_block(&bad, c.state(), &ctx(base)).err(),
        Some(BlockError::FeeBelowBase)
    );
    let a = c.process_block(&bad, NOW).unwrap();
    assert_eq!(a.failed, vec![ids::block_id(&bad.header)]);

    let good = c.mine_regtest_block_with(to, vec![exact], t + 2).unwrap();
    let a = c.process_block(&good, NOW).unwrap();
    assert!(a.failed.is_empty());
    assert_eq!(c.tip().unwrap().id, ids::block_id(&good.header));
}
