//! Propiedad: con `txindex` y `addrindex` encendidos, después de cualquier secuencia de bloques
//! conectados y desconectados (reorganizaciones de hasta 20), los índices guardados son
//! **byte a byte** iguales a los de aplicar de cero la cadena activa, y responden lo mismo que un
//! modelo ingenuo que recorre la cadena. Las monedas por compromiso con el índice son las mismas
//! que barriendo el UTXO.
//!
//! Lo mismo para la cartera vigilada (columna `wallet`): sus eventos son los de `addrindex` de
//! los compromisos vigilados, byte a byte iguales a aplicar de cero la cadena activa.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod comun;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use comun::{Rng, from_scratch, random_block};
use quantic_chainstate::{AddrEvent, ChainState, Indices, TxLocation};
use quantic_consensus::validation::ConnectSummary;
use quantic_crypto::ids;
use quantic_primitives::{Block, Hash48, OutPoint, TxOut};
use quantic_storage::{Column, KvStore, MemoryStore};

const AMBOS: Indices = Indices {
    tx: true,
    addr: true,
};

fn dump(s: &MemoryStore, col: Column) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut v = Vec::new();
    s.for_each(col, &mut |k, x| {
        v.push((k.to_vec(), x.to_vec()));
        true
    })
    .unwrap();
    v
}

/// Modelo ingenuo: dónde está cada tx y los movimientos de cada compromiso.
fn modelo(
    chain: &[Block],
) -> (
    HashMap<Hash48, TxLocation>,
    BTreeMap<Hash48, Vec<AddrEvent>>,
) {
    let mut txs = HashMap::new();
    let mut ev: BTreeMap<Hash48, Vec<AddrEvent>> = BTreeMap::new();
    let mut salidas: HashMap<OutPoint, TxOut> = HashMap::new();
    for (i, b) in chain.iter().enumerate() {
        let height = i as u64 + 1;
        let block = ids::block_id(&b.header);
        for (ti, tx) in b.txs.iter().enumerate() {
            let txid = ids::txid(tx);
            let position = ti as u32;
            txs.insert(
                txid,
                TxLocation {
                    block,
                    height,
                    position,
                },
            );
            // Las salidas de esta tx primero en el mapa: en el bloque, una tx posterior puede
            // gastarlas.
            for (vout, o) in tx.outputs.iter().enumerate() {
                salidas.insert(
                    OutPoint {
                        txid,
                        vout: vout as u32,
                    },
                    o.clone(),
                );
            }
            if ti > 0 {
                for (n, inp) in tx.inputs.iter().enumerate() {
                    let o = &salidas[&inp.prevout];
                    ev.entry(o.commitment).or_default().push(AddrEvent {
                        height,
                        position,
                        txid,
                        what: Err(n as u32),
                        value: o.value.0,
                        coinbase: false,
                        prevout: Some(inp.prevout),
                    });
                }
            }
            for (vout, o) in tx.outputs.iter().enumerate() {
                if o.value.0 == 0 {
                    continue;
                }
                ev.entry(o.commitment).or_default().push(AddrEvent {
                    height,
                    position,
                    txid,
                    what: Ok(vout as u32),
                    value: o.value.0,
                    coinbase: ti == 0,
                    prevout: None,
                });
            }
        }
    }
    // Orden de la clave: altura, posición, primero salidas y después gastos, por número.
    for v in ev.values_mut() {
        v.sort_by_key(|e| {
            (
                e.height,
                e.position,
                u8::from(e.what.is_err()),
                match e.what {
                    Ok(n) | Err(n) => n,
                },
            )
        });
    }
    (txs, ev)
}

fn check(
    cs: &ChainState,
    store: &MemoryStore,
    chain: &[Block],
    sums: &[ConnectSummary],
    watch: &HashSet<Hash48>,
) {
    // Lo mismo que aplicar la cadena activa de cero.
    let fresh_store = Arc::new(MemoryStore::default());
    let mut fresh = ChainState::new(fresh_store.clone());
    fresh.set_indices(AMBOS);
    fresh.add_watch(watch.iter().copied());
    for (i, (b, s)) in chain.iter().zip(sums).enumerate() {
        fresh.apply_block(b, i as u64 + 1, s).unwrap();
    }
    for col in [Column::TxIndex, Column::AddrIndex, Column::Wallet] {
        assert_eq!(
            dump(store, col),
            dump(&fresh_store, col),
            "{col:?} a la altura {}",
            chain.len()
        );
    }
    // Lo mismo que el modelo ingenuo.
    let (txs, ev) = modelo(chain);
    assert_eq!(dump(store, Column::TxIndex).len(), txs.len());
    for (txid, loc) in &txs {
        assert_eq!(cs.tx_location(txid).unwrap(), Some(*loc));
    }
    for (c, want) in &ev {
        assert_eq!(&cs.addr_events(c).unwrap(), want, "eventos de {c:?}");
        // La cartera: los mismos eventos si se vigila, ninguno si no.
        let w = cs.wallet_events(c).unwrap();
        if watch.contains(c) {
            assert_eq!(&w, want, "cartera, eventos de {c:?}");
        } else {
            assert!(w.is_empty());
        }
    }
    let vigilados = dump(store, Column::Wallet).len();
    let esperados: usize = ev
        .iter()
        .filter(|(c, _)| watch.contains(c))
        .map(|(_, v)| v.len())
        .sum();
    assert_eq!(vigilados, esperados);
    // Monedas por compromiso: índice = barrido del UTXO.
    let utxo = from_scratch(chain);
    let cs_set: HashSet<Hash48> = ev.keys().copied().collect();
    let mut got = cs.coins_with_commitments(&cs_set).unwrap();
    got.sort_by_key(|(op, _)| *op);
    let want: Vec<_> = utxo
        .into_iter()
        .filter(|(_, c)| cs_set.contains(&c.out.commitment))
        .collect();
    assert_eq!(got, want);
}

/// Dos pasadas con la misma semilla (dan los mismos bloques): la primera junta todos los
/// compromisos que aparecen (también en ramas abandonadas) y la segunda vigila la mitad desde
/// el principio.
fn run(seed: u64, steps: usize) {
    let todos = run_con(seed, steps, &HashSet::new());
    let mitad: HashSet<Hash48> = todos.into_iter().filter(|c| c.0[0] % 2 == 0).collect();
    run_con(seed, steps, &mitad);
}

fn run_con(seed: u64, steps: usize, watch: &HashSet<Hash48>) -> HashSet<Hash48> {
    let mut vistos = HashSet::new();
    let mut rng = Rng(seed | 1);
    let store = Arc::new(MemoryStore::default());
    let mut cs = ChainState::new(store.clone());
    cs.set_indices(AMBOS);
    cs.add_watch(watch.iter().copied());
    let mut chain: Vec<Block> = Vec::new();
    let mut sums: Vec<ConnectSummary> = Vec::new();
    for _ in 0..steps {
        if !chain.is_empty() && rng.below(3) == 0 {
            let depth = 1 + rng.below(chain.len().min(20) as u64) as usize;
            for _ in 0..depth {
                let b = chain.pop().unwrap();
                sums.pop();
                let prev = chain
                    .last()
                    .map_or(Hash48::ZERO, |p| ids::block_id(&p.header));
                cs.undo_block(&b, (prev, chain.len() as u64)).unwrap();
            }
        } else {
            let utxo = from_scratch(&chain);
            let prev = chain
                .last()
                .map_or(Hash48::ZERO, |p| ids::block_id(&p.header));
            let h = chain.len() as u64 + 1;
            let (b, s) = random_block(&mut rng, &utxo, prev, h);
            vistos.extend(
                b.txs
                    .iter()
                    .flat_map(|t| t.outputs.iter().map(|o| o.commitment)),
            );
            cs.apply_block(&b, h, &s).unwrap();
            chain.push(b);
            sums.push(s);
        }
        check(&cs, &store, &chain, &sums, watch);
    }
    vistos
}

#[test]
fn indices_iguales_a_reconstruidos_semillas_fijas() {
    for seed in 1..=20u64 {
        run(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), 60);
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(24))]
    #[test]
    fn indices_iguales_a_reconstruidos(seed: u64, steps in 1usize..60) {
        run(seed, steps);
    }
}

/// Sin índices, no se escribe nada en sus columnas y las consultas no responden.
#[test]
fn apagados_no_escriben_nada() {
    let mut rng = Rng(7);
    let store = Arc::new(MemoryStore::default());
    let cs = ChainState::new(store.clone());
    let mut chain = Vec::new();
    for h in 1..=10u64 {
        let utxo = from_scratch(&chain);
        let prev = chain
            .last()
            .map_or(Hash48::ZERO, |p: &Block| ids::block_id(&p.header));
        let (b, s) = random_block(&mut rng, &utxo, prev, h);
        cs.apply_block(&b, h, &s).unwrap();
        chain.push(b);
    }
    assert!(dump(&store, Column::TxIndex).is_empty());
    assert!(dump(&store, Column::AddrIndex).is_empty());
    assert!(dump(&store, Column::Wallet).is_empty());
    let txid = ids::txid(&chain[0].txs[0]);
    assert_eq!(cs.tx_location(&txid).unwrap(), None);
    let c = chain[0].txs[0].outputs[0].commitment;
    assert!(cs.addr_events(&c).unwrap().is_empty());
}
