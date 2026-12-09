//! Propiedad: después de cualquier secuencia de bloques conectados y desconectados (reorgs de
//! hasta 20), el UTXO guardado es igual al que se recalcula desde cero con la cadena activa.
//! Los bloques al azar gastan monedas de bloques anteriores y salidas creadas en el mismo
//! bloque (el caso del doble gasto corregido), y tienen salidas de commit (valor 0).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::{collections::BTreeMap, sync::Arc};

use quantic_chainstate::ChainState;
use quantic_consensus::validation::{Coin, ConnectSummary, UtxoView};
use quantic_crypto::ids;
use quantic_primitives::{
    Amount, Block, BlockHeader, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_storage::{Column, KvStore, MemoryStore};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn hash(&mut self) -> Hash48 {
        let mut h = [0u8; 48];
        for c in h.chunks_mut(8) {
            c.copy_from_slice(&self.next().to_le_bytes());
        }
        Hash48(h)
    }
}

type Utxo = BTreeMap<OutPoint, Coin>;

/// UTXO desde cero: recorre la cadena activa (alturas 1, 2, …) sin atajos.
fn from_scratch(chain: &[Block]) -> Utxo {
    let mut u = Utxo::new();
    for (h, b) in chain.iter().enumerate() {
        for (ti, tx) in b.txs.iter().enumerate() {
            if ti > 0 {
                for i in &tx.inputs {
                    assert!(
                        u.remove(&i.prevout).is_some(),
                        "el modelo gastó algo que no había"
                    );
                }
            }
            let id = ids::txid(tx);
            for (vout, o) in tx.outputs.iter().enumerate() {
                if o.value == Amount::ZERO {
                    continue;
                }
                u.insert(
                    OutPoint {
                        txid: id,
                        vout: vout as u32,
                    },
                    Coin {
                        out: o.clone(),
                        height: h as u64 + 1,
                        coinbase: ti == 0,
                    },
                );
            }
        }
    }
    u
}

fn pay(rng: &mut Rng) -> TxOut {
    TxOut::pay(Amount(1 + rng.below(1_000_000)), rng.hash())
}

fn commit(rng: &mut Rng) -> TxOut {
    TxOut {
        value: Amount::ZERO,
        commitment: rng.hash(),
        reveal: Some(rng.hash()),
    }
}

/// Bloque al azar sobre `utxo`, con su resumen (lo que `connect_block` devolvería).
fn random_block(rng: &mut Rng, utxo: &Utxo, prev: Hash48, height: u64) -> (Block, ConnectSummary) {
    let mut txs = vec![Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint::NULL,
            sequence: 0,
            witness: Witness::default(),
        }],
        outputs: vec![pay(rng), pay(rng)],
        lock_time: height as u32,
        extensions: Vec::new(),
    }];
    let mut spendable: Vec<(OutPoint, Coin)> = Vec::new();
    for (o, c) in utxo {
        if rng.below(3) == 0 {
            spendable.push((*o, c.clone()));
        }
    }
    let mut summary = ConnectSummary::default();
    for _ in 0..rng.below(6) {
        // Entradas: monedas viejas o salidas de este mismo bloque.
        let mut inputs = Vec::new();
        for _ in 0..1 + rng.below(3) {
            if spendable.is_empty() {
                break;
            }
            let k = rng.below(spendable.len() as u64) as usize;
            let (op, coin) = spendable.swap_remove(k);
            summary.spent.push((op, coin));
            inputs.push(TxIn {
                prevout: op,
                sequence: u32::MAX,
                witness: Witness::default(),
            });
        }
        if inputs.is_empty() {
            break;
        }
        let mut outputs: Vec<TxOut> = (0..1 + rng.below(3)).map(|_| pay(rng)).collect();
        if rng.below(4) == 0 {
            outputs.push(commit(rng));
        }
        let tx = Transaction {
            version: 1,
            inputs,
            outputs,
            lock_time: 0,
            extensions: Vec::new(),
        };
        let id = ids::txid(&tx);
        for (vout, o) in tx.outputs.iter().enumerate() {
            // La mitad de las salidas nuevas se pueden gastar en el mismo bloque.
            if o.value != Amount::ZERO && rng.below(2) == 0 {
                spendable.push((
                    OutPoint {
                        txid: id,
                        vout: vout as u32,
                    },
                    Coin {
                        out: o.clone(),
                        height,
                        coinbase: false,
                    },
                ));
            }
        }
        txs.push(tx);
    }
    let mut b = Block {
        header: BlockHeader {
            version: 1,
            prev_block: prev,
            merkle_root: Hash48::ZERO,
            witness_root: Hash48::ZERO,
            time: height,
            bits: 0,
            nonce: rng.next() as u32,
        },
        aux_pow: None,
        txs,
    };
    b.header.merkle_root = ids::tx_merkle_root(&b);
    (b, summary)
}

fn check(cs: &ChainState, store: &MemoryStore, chain: &[Block]) {
    let want = from_scratch(chain);
    let mut n = 0;
    store
        .for_each(Column::Utxo, &mut |_, _| {
            n += 1;
            true
        })
        .unwrap();
    assert_eq!(n, want.len(), "tamaño del UTXO a la altura {}", chain.len());
    for (op, c) in &want {
        assert_eq!(cs.coin(op).as_ref(), Some(c), "moneda {op:?}");
    }
}

fn run(seed: u64, steps: usize) {
    let mut rng = Rng(seed | 1);
    let store = Arc::new(MemoryStore::default());
    let cs = ChainState::new(store.clone());
    let mut chain: Vec<Block> = Vec::new();
    for _ in 0..steps {
        if !chain.is_empty() && rng.below(3) == 0 {
            // Reorganización: deshace 1..=min(20, altura) bloques, uno por uno.
            let depth = 1 + rng.below(chain.len().min(20) as u64) as usize;
            for _ in 0..depth {
                let b = chain.pop().unwrap();
                let prev = chain
                    .last()
                    .map_or(Hash48::ZERO, |p| ids::block_id(&p.header));
                cs.undo_block(&b, (prev, chain.len() as u64)).unwrap();
                check(&cs, &store, &chain);
            }
        } else {
            let utxo = from_scratch(&chain);
            let prev = chain
                .last()
                .map_or(Hash48::ZERO, |p| ids::block_id(&p.header));
            let h = chain.len() as u64 + 1;
            let (b, s) = random_block(&mut rng, &utxo, prev, h);
            cs.apply_block(&b, h, &s).unwrap();
            chain.push(b);
            check(&cs, &store, &chain);
        }
    }
}

#[test]
fn utxo_igual_al_recalculado_semillas_fijas() {
    for seed in 1..=40u64 {
        run(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 120);
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]
    #[test]
    fn utxo_igual_al_recalculado(seed: u64, steps in 1usize..150) {
        run(seed, steps);
    }
}
