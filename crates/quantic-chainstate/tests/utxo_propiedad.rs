//! Propiedad: después de cualquier secuencia de bloques conectados y desconectados (reorgs de
//! hasta 20), el UTXO guardado es igual al que se recalcula desde cero con la cadena activa.
//! Los bloques al azar gastan monedas de bloques anteriores y salidas creadas en el mismo
//! bloque (el caso del doble gasto corregido), y tienen salidas de commit (valor 0).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod comun;

use std::sync::Arc;

use comun::{Rng, from_scratch, random_block};
use quantic_chainstate::ChainState;
use quantic_consensus::validation::UtxoView;
use quantic_crypto::ids;
use quantic_primitives::{Block, Hash48};
use quantic_storage::{Column, KvStore, MemoryStore};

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
