//! Una salida creada y gastada en el mismo bloque no queda en el UTXO: no se puede volver a
//! gastar en un bloque posterior, y al deshacer el bloque no reaparece.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{
    ChainParams, emission::subsidy, genesis::REGTEST_GENESIS_TIME, validation::UtxoView,
};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::{
    AccountKeys,
    builder::{commitment as address, sign_input},
};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;

fn pay(k: &AccountKeys, op: OutPoint, out: &TxOut, fee: u64) -> Transaction {
    let mut tx = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: op,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(out.value.0 - fee), address(k))],
        lock_time: 0,
        extensions: Vec::new(),
    };
    sign_input(&mut tx, 0, std::slice::from_ref(out), k).unwrap();
    tx
}

struct W {
    c: Chain,
    k: AccountKeys,
    t: u64,
}

impl W {
    fn block_on(&mut self, prev: Hash48, txs: Vec<Transaction>) -> Option<Hash48> {
        self.t += 100;
        let h = self.c.entry(&prev).unwrap().height + 1;
        let mut all = vec![coinbase(h, subsidy(h), address(&self.k))];
        all.extend(txs);
        let b = mine(self.c.params(), prev, self.t, all);
        match self.c.process_block(&b, NOW) {
            Ok(a) if a.failed.is_empty() => Some(ids::block_id(&b.header)),
            _ => None,
        }
    }
    fn tip(&self) -> Hash48 {
        self.c.tip().unwrap().id
    }
}

#[test]
fn salida_gastada_en_su_mismo_bloque_no_se_gasta_dos_veces() {
    let c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
    let mut w = W {
        c,
        k: test_keys(0),
        t: REGTEST_GENESIS_TIME,
    };
    let first = w.block_on(w.tip(), Vec::new()).unwrap();
    let cb = w.c.block(&first).unwrap().unwrap().txs[0].clone();
    for _ in 0..105 {
        w.block_on(w.tip(), Vec::new()).unwrap();
    }
    let cb_op = OutPoint {
        txid: ids::txid(&cb),
        vout: 0,
    };
    let parent = pay(&w.k, cb_op, &cb.outputs[0], 100_000);
    let pop = OutPoint {
        txid: ids::txid(&parent),
        vout: 0,
    };
    let child = pay(&w.k, pop, &parent.outputs[0], 100_000);
    let cop = OutPoint {
        txid: ids::txid(&child),
        vout: 0,
    };
    let fork = w.tip();
    let b1 = w.block_on(fork, vec![parent.clone(), child]).unwrap();
    assert!(
        w.c.state().coin(&pop).is_none(),
        "gastada en el mismo bloque"
    );
    assert!(w.c.state().coin(&cop).is_some());

    // Volver a gastarla en el bloque siguiente es doble gasto: ni la mempool la acepta ni un
    // bloque la conecta.
    let again = pay(&w.k, pop, &parent.outputs[0], 200_000);
    let mut mp = quantic_mempool::Mempool::default();
    assert_eq!(
        mp.accept(
            again.clone(),
            w.c.state(),
            &quantic_node::pool::accept_ctx(&w.c)
        ),
        Err(quantic_mempool::MempoolError::MissingInput)
    );
    assert!(w.block_on(b1, vec![again]).is_none());
    assert_eq!(w.tip(), b1);

    // Reorganización que deshace b1: vuelve la coinbase, no las salidas de b1.
    let f1 = w.block_on(fork, Vec::new()).unwrap();
    let f2 = w.block_on(f1, Vec::new()).unwrap();
    assert_eq!(w.tip(), f2);
    assert!(w.c.state().coin(&cb_op).is_some());
    assert!(w.c.state().coin(&pop).is_none(), "no reaparece al deshacer");
    assert!(w.c.state().coin(&cop).is_none());
}
