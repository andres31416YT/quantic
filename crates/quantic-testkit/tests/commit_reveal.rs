//! Commit-reveal con la regla del commit más antiguo (C13, issue #18), sobre la cadena real.
//! El "atacante" usa las mismas llaves que la víctima: es lo que lograría una computadora
//! cuántica que las rompe al verlas en el mempool.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{
    ChainParams,
    commit_reveal::{commit_key, commitment},
    emission::subsidy,
    genesis::REGTEST_GENESIS_TIME,
};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Block, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::{
    AccountKeys,
    builder::{commitment as address, sign_input},
};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;
const FEE: u64 = 50_000;

#[derive(Clone)]
struct Coin {
    op: OutPoint,
    out: TxOut,
}

fn tx(keys: &AccountKeys, coin: &Coin, outputs: Vec<TxOut>) -> Transaction {
    let mut t = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: coin.op,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs,
        lock_time: 0,
        extensions: Vec::new(),
    };
    sign_input(&mut t, 0, std::slice::from_ref(&coin.out), keys).unwrap();
    t
}

/// Pago de `coin` a `to` (la revelación).
fn pay(keys: &AccountKeys, coin: &Coin, to: Hash48) -> Transaction {
    tx(
        keys,
        coin,
        vec![TxOut::pay(Amount(coin.out.value.0 - FEE), to)],
    )
}

/// Commit para la revelación `reveal`, pagado con `funds`.
fn commit(keys: &AccountKeys, funds: &Coin, reveal: &Transaction) -> Transaction {
    let leaf = keys.leaf_a().hash();
    tx(
        keys,
        funds,
        vec![
            TxOut::commit(commit_key(&leaf), commitment(&ids::txid(reveal), &leaf)),
            TxOut::pay(Amount(funds.out.value.0 - FEE), address(keys)),
        ],
    )
}

struct World {
    c: Chain,
    alice: AccountKeys,
    t: u64,
    /// Coinbases maduras de alice, de los bloques 1..=10.
    cbs: Vec<Coin>,
}

impl World {
    fn new(emergency_from: u64) -> Self {
        let mut p = ChainParams::regtest();
        p.emergency_from_height = Some(emergency_from);
        let c = Chain::open(Arc::new(MemoryStore::default()), p).unwrap();
        let mut w = Self {
            c,
            alice: test_keys(0),
            t: REGTEST_GENESIS_TIME,
            cbs: Vec::new(),
        };
        for _ in 0..110 {
            let id = w.block(Vec::new()).unwrap();
            let cb = w.c.block(&id).unwrap().unwrap().txs[0].clone();
            if w.cbs.len() < 10 {
                w.cbs.push(Coin {
                    op: OutPoint {
                        txid: ids::txid(&cb),
                        vout: 0,
                    },
                    out: cb.outputs[0].clone(),
                });
            }
        }
        w
    }

    /// Mina un bloque con `txs` sobre la punta. `None` si quedó inválido.
    fn block(&mut self, txs: Vec<Transaction>) -> Option<Hash48> {
        self.t += 1;
        let b = self
            .c
            .mine_regtest_block_with(address(&self.alice), txs, self.t)
            .unwrap();
        self.submit(&b)
    }

    fn submit(&mut self, b: &Block) -> Option<Hash48> {
        let a = self.c.process_block(b, NOW).unwrap();
        a.failed.is_empty().then(|| ids::block_id(&b.header))
    }

    fn empty(&mut self, n: u64) {
        for _ in 0..n {
            self.block(Vec::new()).unwrap();
        }
    }

    /// Bloque sobre `prev` (para armar otra rama).
    fn block_on(&mut self, prev: Hash48, txs: Vec<Transaction>) -> Block {
        let h = self.c.entry(&prev).unwrap().height + 1;
        self.t += 1;
        let mut all = vec![coinbase(h, subsidy(h), address(&self.alice))];
        all.extend(txs);
        mine(self.c.params(), prev, self.t, all)
    }
}

#[test]
fn solo_vale_el_commit_mas_antiguo_aunque_el_otro_sea_profundo() {
    let mut w = World::new(140);
    let mallory = address(&test_keys(9));
    let bob = address(&test_keys(1));
    let target = w.cbs[0].clone();
    let honest = pay(&w.alice, &target, bob);
    let thief = pay(&w.alice, &target, mallory);
    // El dueño hace su commit; un bloque después, el atacante el suyo.
    let ch = commit(&w.alice, &w.cbs[1], &honest);
    let ct = commit(&w.alice, &w.cbs[2], &thief);
    w.block(vec![ch]).unwrap();
    w.block(vec![ct]).unwrap();
    // Mucho después (válvula activa desde 140): los dos commits tienen profundidad de sobra.
    w.empty(40);
    assert!(
        w.block(vec![thief]).is_none(),
        "el commit del atacante es más nuevo"
    );
    assert!(w.block(vec![honest]).is_some());
}

#[test]
fn reorganizacion_que_quita_el_commit_honesto_promueve_el_siguiente() {
    let mut w = World::new(140);
    let mallory = address(&test_keys(9));
    let bob = address(&test_keys(1));
    let target = w.cbs[0].clone();
    let honest = pay(&w.alice, &target, bob);
    let thief = pay(&w.alice, &target, mallory);
    let ch = commit(&w.alice, &w.cbs[1], &honest);
    let ct = commit(&w.alice, &w.cbs[2], &thief);
    let fork_point = w.c.tip().unwrap().id;
    w.block(vec![ch]).unwrap();
    w.block(vec![ct.clone()]).unwrap();
    // Rama alternativa desde antes del commit honesto, con solo el del atacante, y más larga.
    let b1 = w.block_on(fork_point, vec![ct]);
    let b1_id = ids::block_id(&b1.header);
    w.submit(&b1).unwrap();
    let b2 = w.block_on(b1_id, Vec::new());
    let b2_id = ids::block_id(&b2.header);
    w.submit(&b2).unwrap();
    let b3 = w.block_on(b2_id, Vec::new());
    w.submit(&b3).unwrap();
    assert_eq!(
        w.c.tip().unwrap().id,
        ids::block_id(&b3.header),
        "no reorganizó"
    );
    w.empty(40);
    assert!(w.block(vec![honest]).is_none(), "su commit ya no existe");
    assert!(
        w.block(vec![thief]).is_some(),
        "el del atacante pasó a ser el más antiguo"
    );
}

#[test]
fn cada_commit_sirve_para_un_solo_gasto() {
    let mut w = World::new(140);
    let bob = address(&test_keys(1));
    let (u1, u2) = (w.cbs[0].clone(), w.cbs[3].clone());
    let r1 = pay(&w.alice, &u1, bob);
    let r2 = pay(&w.alice, &u2, bob);
    w.block(vec![commit(&w.alice, &w.cbs[1], &r1)]).unwrap();
    w.block(vec![commit(&w.alice, &w.cbs[2], &r2)]).unwrap();
    w.empty(40);
    // El más antiguo es el de r1: r2 tiene que esperar a que se consuma.
    assert!(w.block(vec![r2.clone()]).is_none());
    // Dos revelaciones de la misma hoja en un bloque: la segunda no tiene commit disponible.
    assert!(w.block(vec![r1.clone(), r2.clone()]).is_none());
    assert!(w.block(vec![r1]).is_some());
    assert!(w.block(vec![r2]).is_some());
}

#[test]
fn con_la_valvula_apagada_no_hace_falta_commit() {
    let mut w = World::new(u64::MAX);
    let bob = address(&test_keys(1));
    let r = pay(&w.alice, &w.cbs[0].clone(), bob);
    assert!(w.block(vec![r]).is_some());
    assert!(ChainParams::mainnet().emergency_from_height.is_none());
    assert!(ChainParams::testnet().emergency_from_height.is_none());
    assert!(ChainParams::regtest().emergency_from_height.is_none());
}

#[test]
fn la_hoja_de_politica_tambien_exige_commit() {
    // L2-3: un gasto de la hoja 0x03 publica llaves híbridas, así que con la válvula activa
    // necesita su commit, igual que la hoja A.
    use quantic_crypto::{hybrid, mldsa, schnorr};
    use quantic_script::{Leaf, leaf::single_commitment};
    use quantic_wallet::policy::{combine, multisig, sign_part};
    let mut w = World::new(140);
    let k = hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[3; 32]).unwrap(),
        mldsa: mldsa::SecretKey::from_seed(&[4; 32]),
    };
    let p = multisig(1, &[k.public()]).unwrap();
    let leaf = Leaf::Policy(p.clone());
    let lh = leaf.hash();
    let v = w.cbs[0].out.value.0 / 2 - FEE;
    let fund = tx(
        &w.alice,
        &w.cbs[0],
        vec![
            TxOut::pay(Amount(v), single_commitment(&leaf)),
            TxOut::pay(Amount(v), single_commitment(&leaf)),
        ],
    );
    w.block(vec![fund.clone()]).unwrap();
    let reveal = |vout: u32| {
        let out = fund.outputs[vout as usize].clone();
        let mut t = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: ids::txid(&fund),
                    vout,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(Amount(v - FEE), address(&test_keys(1)))],
            lock_time: 0,
            extensions: Vec::new(),
        };
        let part = sign_part(&t, 0, std::slice::from_ref(&out), &p, &k).unwrap();
        t.inputs[0].witness = combine(&p, &[], None, &[(0, part)]).unwrap();
        t
    };
    let (with, without) = (reveal(0), reveal(1));
    // Commit de la hoja 0x03 para `with`, antes de la válvula.
    let c = tx(
        &w.alice,
        &w.cbs[1],
        vec![
            TxOut::commit(commit_key(&lh), commitment(&ids::txid(&with), &lh)),
            TxOut::pay(Amount(w.cbs[1].out.value.0 - FEE), address(&w.alice)),
        ],
    );
    w.block(vec![c]).unwrap();
    // Válvula activa (desde 140) y commit con profundidad de sobra.
    w.empty(30);
    assert!(w.block(vec![without]).is_none(), "sin commit propio");
    assert!(w.block(vec![with]).is_some());
}
