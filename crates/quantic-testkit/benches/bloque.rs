#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Verificación de un bloque lleno (M0-12): `check_block` + `connect_block` sobre un bloque de
//! 8 MB con transacciones de una entrada híbrida (Schnorr + ML-DSA-87) firmadas de verdad.
//!
//! ```text
//! cargo bench -p quantic-testkit --bench bloque                         # una implementación
//! cargo bench -p quantic-testkit --bench bloque --features dual-verify  # producción
//! ```
//!
//! Mide con todos los núcleos y con 1, 2 y 4 hilos de rayon.
use std::collections::HashMap;

use criterion::{Criterion, criterion_group, criterion_main};
use quantic_consensus::{
    ChainParams,
    emission::subsidy,
    validation::{BlockContext, Coin, UtxoView, check_block, connect_block},
};
use quantic_crypto::ids;
use quantic_primitives::{
    Amount, Block, BlockHeader, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_testkit::{coinbase, test_keys};
use quantic_wallet::builder::{commitment, sign_input};

const HEIGHT: u64 = 10_000;
const BASE_FEE: u64 = 1;

struct Utxos(HashMap<OutPoint, Coin>);

impl UtxoView for Utxos {
    fn coin(&self, op: &OutPoint) -> Option<Coin> {
        self.0.get(op).cloned()
    }
}

/// Bloque de hasta `max_bytes` con tx de 1 entrada y 1 salida, y el UTXO que gastan.
fn full_block(params: &ChainParams, max_bytes: u64) -> (Block, Utxos, usize) {
    let keys = test_keys(0);
    let to = commitment(&keys);
    let mut utxos = HashMap::new();
    let mut txs = vec![coinbase(HEIGHT, subsidy(HEIGHT), to)];
    let mut size = 200 + txs[0].to_bytes().len() as u64;
    for i in 0u32.. {
        let op = OutPoint {
            txid: quantic_crypto::hash::sha3_384(&i.to_le_bytes()),
            vout: 0,
        };
        let prev = TxOut::pay(Amount(1_000_000_000), to);
        let mut tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: op,
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(Amount(1_000_000_000 - 20_000), to)],
            lock_time: 0,
            extensions: Vec::new(),
        };
        sign_input(&mut tx, 0, std::slice::from_ref(&prev), &keys).unwrap();
        let len = tx.to_bytes().len() as u64;
        if size + len > max_bytes {
            break;
        }
        size += len;
        utxos.insert(
            op,
            Coin {
                out: prev,
                height: 1,
                coinbase: false,
            },
        );
        txs.push(tx);
    }
    let n = txs.len() - 1;
    let mut b = Block {
        header: BlockHeader {
            version: 1,
            prev_block: Hash48::ZERO,
            merkle_root: Hash48::ZERO,
            witness_root: Hash48::ZERO,
            time: 1,
            bits: params.pow_limit_bits,
            nonce: 0,
        },
        aux_pow: None,
        txs,
    };
    b.header.merkle_root = ids::tx_merkle_root(&b);
    b.header.witness_root = ids::witness_merkle_root(&b);
    (b, Utxos(utxos), n)
}

fn ctx(params: &ChainParams) -> BlockContext<'_> {
    BlockContext {
        params,
        height: HEIGHT,
        median_time_past: 0,
        now: 2,
        expected_bits: params.pow_limit_bits,
        base_fee: BASE_FEE,
        size_limits: (params.max_block_bytes, params.max_block_bytes),
        emergency: false,
        commits: None,
        mtp: None,
    }
}

fn bench(c: &mut Criterion) {
    let params = ChainParams::mainnet();
    let (block, utxos, inputs) = full_block(&params, params.max_block_bytes);
    let bytes = block.to_bytes().len();
    // Comprobación previa: el bloque es válido.
    check_block(&block, &ctx(&params)).expect("check_block");
    connect_block(&block, &utxos, &ctx(&params)).expect("connect_block");
    let dual = cfg!(feature = "dual-verify");
    eprintln!(
        "bloque: {bytes} B, {inputs} entradas híbridas, verificación {}, {} núcleos",
        if dual {
            "doble (producción)"
        } else {
            "simple"
        },
        std::thread::available_parallelism().map_or(1, |n| n.get())
    );
    let mut g = c.benchmark_group(if dual {
        "bloque_8mb_doble"
    } else {
        "bloque_8mb_simple"
    });
    g.sample_size(10);
    g.bench_function("todos_los_nucleos", |b| {
        b.iter(|| {
            check_block(&block, &ctx(&params)).unwrap();
            connect_block(&block, &utxos, &ctx(&params)).unwrap()
        })
    });
    for threads in [1usize, 2, 4] {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        g.bench_function(format!("{threads}_hilos"), |b| {
            b.iter(|| {
                pool.install(|| {
                    check_block(&block, &ctx(&params)).unwrap();
                    connect_block(&block, &utxos, &ctx(&params)).unwrap()
                })
            })
        });
    }
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
