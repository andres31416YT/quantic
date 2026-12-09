//! Versiones de hoja extensibles (L2-2) sobre la cadena real: una hoja desconocida se gasta
//! en un bloque con 1, 3, 5 o 16 elementos de testigo; una hoja 0x01 con 4 hace inválido el
//! bloque.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{ChainParams, emission::subsidy, genesis::REGTEST_GENESIS_TIME};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_script::Leaf;
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::builder::{commitment as address, sign_input};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;
const FEE: u64 = 200_000;

struct World {
    c: Chain,
    t: u64,
}

impl World {
    fn new() -> (Self, Vec<(OutPoint, TxOut)>) {
        let c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
        let mut w = Self {
            c,
            t: REGTEST_GENESIS_TIME,
        };
        let mut cbs = Vec::new();
        for _ in 0..110 {
            let b = w.block(Vec::new());
            assert!(b.1, "bloque vacío inválido");
            let cb = w.c.block(&b.0).unwrap().unwrap().txs[0].clone();
            if cbs.len() < 5 {
                cbs.push((
                    OutPoint {
                        txid: ids::txid(&cb),
                        vout: 0,
                    },
                    cb.outputs[0].clone(),
                ));
            }
        }
        (w, cbs)
    }

    /// Mina sobre la punta. Devuelve (id, ¿quedó como punta válida?).
    fn block(&mut self, txs: Vec<Transaction>) -> (Hash48, bool) {
        self.t += 1;
        let tip = self.c.tip().unwrap().id;
        let h = self.c.height() + 1;
        let mut all = vec![coinbase(h, subsidy(h), address(&test_keys(0)))];
        all.extend(txs);
        let b = mine(self.c.params(), tip, self.t, all);
        let id = ids::block_id(&b.header);
        let ok = matches!(self.c.process_block(&b, NOW), Ok(a) if a.failed.is_empty())
            && self.c.tip().unwrap().id == id;
        (id, ok)
    }
}

/// Paga una coinbase de alice a una salida comprometida con `leaf`.
fn fund(cb: &(OutPoint, TxOut), commitment: Hash48) -> Transaction {
    let mut t = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: cb.0,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(cb.1.value.0 - FEE), commitment)],
        lock_time: 0,
        extensions: Vec::new(),
    };
    sign_input(&mut t, 0, std::slice::from_ref(&cb.1), &test_keys(0)).unwrap();
    t
}

fn spend_with(prev: &Transaction, witness: Vec<Vec<u8>>) -> Transaction {
    Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint {
                txid: ids::txid(prev),
                vout: 0,
            },
            sequence: u32::MAX,
            witness: Witness(witness),
        }],
        outputs: vec![TxOut::pay(
            Amount(prev.outputs[0].value.0 - FEE),
            address(&test_keys(1)),
        )],
        lock_time: 0,
        extensions: Vec::new(),
    }
}

#[test]
fn hoja_desconocida_con_cualquier_forma_vale_en_un_bloque() {
    let (mut w, cbs) = World::new();
    let u = Leaf::Unknown {
        version: 0x42,
        data: b"QIP futuro".to_vec(),
    };
    let funds: Vec<Transaction> = cbs[..4].iter().map(|c| fund(c, u.hash())).collect();
    assert!(w.block(funds.clone()).1);
    let spends: Vec<Transaction> = [1usize, 3, 5, 16]
        .iter()
        .zip(&funds)
        .map(|(&n, f)| {
            let mut wit = vec![u.encode()];
            if n > 1 {
                wit.push(Vec::new());
            }
            wit.extend((2..n).map(|i| vec![i as u8; 64]));
            spend_with(f, wit)
        })
        .collect();
    assert!(
        w.block(spends).1,
        "las cuatro formas son válidas en consenso"
    );
}

#[test]
fn hoja_hibrida_con_un_elemento_de_mas_invalida_el_bloque() {
    let (mut w, cbs) = World::new();
    let keys = test_keys(0);
    let f = fund(&cbs[0], address(&keys));
    assert!(w.block(vec![f.clone()]).1);
    let mut t = spend_with(&f, Vec::new());
    sign_input(&mut t, 0, std::slice::from_ref(&f.outputs[0]), &keys).unwrap();
    assert_eq!(t.inputs[0].witness.0.len(), 3);
    let good = t.clone();
    t.inputs[0].witness.0.push(Vec::new());
    assert!(!w.block(vec![t]).1, "0x01 con 4 elementos");
    assert!(w.block(vec![good]).1, "y con 3 sí");
}
