//! Hoja de política 0x03 (L2-3) sobre la cadena real y la mempool: multifirma 2-de-3, HTLC con
//! SHA-256 (éxito y vencimiento), salida de canal con `older` y revocación, y la regla de costo
//! por firma en la plantilla de bloque.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{
    ChainParams, blocksize::tx_cost, emission::subsidy, genesis::REGTEST_GENESIS_TIME,
};
use quantic_crypto::{hash, hybrid, ids, mldsa, schnorr};
use quantic_mempool::{Mempool, MempoolError};
use quantic_node::pool::accept_ctx;
use quantic_primitives::{
    Amount, Block, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_script::{
    Leaf,
    leaf::{HashKind, PolicyLeaf, single_commitment},
};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::{
    AccountKeys,
    builder::{commitment as address, sign_input},
    policy::{channel_to_self, combine, htlc, multisig, sign_part, tree2},
};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;
const FEE: u64 = 300_000;

fn key(i: u8) -> hybrid::SecretKey {
    hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[i + 1; 32]).unwrap(),
        mldsa: mldsa::SecretKey::from_seed(&[i + 100; 32]),
    }
}

#[derive(Clone)]
struct Coin {
    op: OutPoint,
    out: TxOut,
}

struct World {
    c: Chain,
    alice: AccountKeys,
    t: u64,
    cbs: Vec<Coin>,
    last_err: String,
}

impl World {
    fn new() -> Self {
        let c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
        let mut w = Self {
            c,
            alice: test_keys(0),
            t: REGTEST_GENESIS_TIME,
            cbs: Vec::new(),
            last_err: String::new(),
        };
        for _ in 0..110 {
            let id = w.block(Vec::new()).unwrap();
            let cb = w.c.block(&id).unwrap().unwrap().txs[0].clone();
            if w.cbs.len() < 8 {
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

    fn height(&self) -> u64 {
        self.c.height()
    }

    /// Mina `txs` sobre la punta (a mano, para que lo juzgue el consenso). `None` si quedó
    /// inválido; el motivo queda en `last_err`.
    fn block(&mut self, txs: Vec<Transaction>) -> Option<Hash48> {
        self.t += 100;
        let tip = self.c.tip().unwrap().id;
        let h = self.height() + 1;
        let mut all = vec![coinbase(h, subsidy(h), address(&self.alice))];
        all.extend(txs);
        let b: Block = mine(self.c.params(), tip, self.t, all);
        match self.c.process_block(&b, NOW) {
            Ok(a) if a.failed.is_empty() => Some(ids::block_id(&b.header)),
            Ok(_) => {
                self.last_err = "falló al conectar".into();
                None
            }
            Err(e) => {
                self.last_err = format!("{e:?}");
                None
            }
        }
    }

    fn pool(&self, tx: &Transaction) -> Result<(), MempoolError> {
        Mempool::new(50_000_000)
            .accept(tx.clone(), self.c.state(), &accept_ctx(&self.c))
            .map(|_| ())
    }

    /// Paga una coinbase de alice a `n` salidas con `commitment`. Devuelve las monedas.
    fn fund(&mut self, commitment: Hash48, n: usize) -> Vec<Coin> {
        let cb = self.cbs.remove(0);
        let each = (cb.out.value.0 - FEE) / n as u64;
        let mut t = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: cb.op,
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: (0..n)
                .map(|_| TxOut::pay(Amount(each), commitment))
                .collect(),
            lock_time: 0,
            extensions: Vec::new(),
        };
        sign_input(&mut t, 0, std::slice::from_ref(&cb.out), &self.alice).unwrap();
        self.block(vec![t.clone()]).expect("fondeo");
        let id = ids::txid(&t);
        (0..n)
            .map(|v| Coin {
                op: OutPoint {
                    txid: id,
                    vout: v as u32,
                },
                out: t.outputs[v].clone(),
            })
            .collect()
    }
}

/// Tx sin testigos que gasta `coins` hacia alice.
fn unsigned(coins: &[Coin], lock_time: u32, sequence: u32) -> (Transaction, Vec<TxOut>) {
    let total: u64 = coins.iter().map(|c| c.out.value.0).sum();
    let tx = Transaction {
        version: 1,
        inputs: coins
            .iter()
            .map(|c| TxIn {
                prevout: c.op,
                sequence,
                witness: Witness::default(),
            })
            .collect(),
        outputs: vec![TxOut::pay(Amount(total - FEE), address(&test_keys(1)))],
        lock_time,
        extensions: Vec::new(),
    };
    (tx, coins.iter().map(|c| c.out.clone()).collect())
}

/// Firma la entrada `i` con la hoja `p` (prueba `path`) y los firmantes `who` (índice, llave).
#[allow(clippy::too_many_arguments)]
fn sign(
    tx: &mut Transaction,
    i: usize,
    spent: &[TxOut],
    p: &PolicyLeaf,
    path: &[Hash48],
    pre: Option<[u8; 32]>,
    who: &[(usize, &hybrid::SecretKey)],
) {
    let parts: Vec<(usize, Vec<u8>)> = who
        .iter()
        .map(|(j, k)| (*j, sign_part(tx, i, spent, p, k).unwrap()))
        .collect();
    tx.inputs[i].witness = combine(p, path, pre, &parts).unwrap();
}

#[test]
fn multifirma_2_de_3_en_la_mempool_y_en_un_bloque() {
    let mut w = World::new();
    let ks = [key(0), key(1), key(2)];
    let pks: Vec<_> = ks.iter().map(|k| k.public()).collect();
    let p = multisig(2, &pks).unwrap();
    let coins = w.fund(single_commitment(&Leaf::Policy(p.clone())), 2);

    // Una firma de dos: inválida en la mempool (se castiga) y en el bloque.
    let (mut bad, spent) = unsigned(&coins[..1], 0, u32::MAX);
    let part = sign_part(&bad, 0, &spent, &p, &ks[0]).unwrap();
    assert!(
        combine(&p, &[], None, &[(0, part.clone())]).is_none(),
        "faltan firmas"
    );
    let one = PolicyLeaf { k: 1, ..p.clone() };
    bad.inputs[0].witness = combine(&one, &[], None, &[(0, part)]).unwrap();
    assert_eq!(w.pool(&bad), Err(MempoolError::BadSignature));
    assert!(w.block(vec![bad]).is_none());

    // Firmas parciales de 0 y 2, combinadas: entra en la mempool y en un bloque.
    let (mut tx, spent) = unsigned(&coins[..1], 0, u32::MAX);
    sign(
        &mut tx,
        0,
        &spent,
        &p,
        &[],
        None,
        &[(2, &ks[2]), (0, &ks[0])],
    );
    assert_eq!(w.pool(&tx), Ok(()));
    assert!(w.block(vec![tx]).is_some(), "{}", w.last_err);
}

#[test]
fn htlc_con_sha256_exito_y_vencimiento() {
    let mut w = World::new();
    let (bob, alice) = (key(3), key(4));
    let secret = [0x77; 32];
    let timeout = u32::try_from(w.height()).unwrap() + 6;
    let (claim, refund) = htlc(
        &bob.public(),
        &alice.public(),
        (HashKind::Sha256, hash::sha256(&secret)),
        timeout,
    )
    .unwrap();
    let (root, p_claim, p_refund) = tree2(&claim, &refund);
    let coins = w.fund(root, 2);

    // Éxito: bob con la preimagen, sin esperar.
    let (mut tx, spent) = unsigned(&coins[..1], 0, u32::MAX);
    sign(
        &mut tx,
        0,
        &spent,
        &claim,
        &p_claim,
        Some([0x78; 32]),
        &[(0, &bob)],
    );
    assert_eq!(
        w.pool(&tx),
        Err(MempoolError::BadSignature),
        "preimagen equivocada"
    );
    sign(
        &mut tx,
        0,
        &spent,
        &claim,
        &p_claim,
        Some(secret),
        &[(0, &bob)],
    );
    assert_eq!(w.pool(&tx), Ok(()));
    assert!(w.block(vec![tx]).is_some(), "{}", w.last_err);

    // Vencimiento: alice con after(timeout). Antes de tiempo la tx no es final.
    let (mut tx, spent) = unsigned(&coins[1..], timeout, 0);
    sign(&mut tx, 0, &spent, &refund, &p_refund, None, &[(0, &alice)]);
    while w.height() < u64::from(timeout) {
        assert_eq!(w.pool(&tx), Err(MempoolError::NonFinal));
        assert!(w.block(vec![tx.clone()]).is_none());
        assert!(w.last_err.contains("NonFinal"), "{}", w.last_err);
        w.block(Vec::new()).unwrap();
    }
    // Con un lock_time menor que `after`, la hoja lo rechaza aunque la tx sea final.
    let (mut early, spent2) = unsigned(&coins[1..], timeout - 1, 0);
    sign(
        &mut early,
        0,
        &spent2,
        &refund,
        &p_refund,
        None,
        &[(0, &alice)],
    );
    assert_eq!(w.pool(&early), Err(MempoolError::BadSignature));
    assert_eq!(w.pool(&tx), Ok(()));
    assert!(w.block(vec![tx]).is_some(), "{}", w.last_err);
}

#[test]
fn canal_espera_to_self_delay_o_revocacion() {
    let mut w = World::new();
    let (owner, other) = (key(5), key(6));
    let secret = [0x31; 32];
    let delay = 5u16;
    let (delayed, revoked) = channel_to_self(
        &owner.public(),
        &other.public(),
        delay,
        hash::sha3_256(&secret),
    )
    .unwrap();
    let (root, p_del, p_rev) = tree2(&delayed, &revoked);
    let coins = w.fund(root, 2);

    // El que cierra: older(5). Con 4 confirmaciones, el consenso (BIP-68) lo frena.
    let (mut tx, spent) = unsigned(&coins[..1], 0, u32::from(delay));
    sign(&mut tx, 0, &spent, &delayed, &p_del, None, &[(0, &owner)]);
    let (mut short, s2) = unsigned(&coins[..1], 0, u32::from(delay) - 1);
    sign(&mut short, 0, &s2, &delayed, &p_del, None, &[(0, &owner)]);
    for _ in 1..delay {
        assert_eq!(w.pool(&tx), Err(MempoolError::SequenceLock));
        assert!(w.block(vec![tx.clone()]).is_none());
        w.block(Vec::new()).unwrap();
    }
    // Con la moneda ya madura para BIP-68, un `sequence` más chico que `older` lo rechaza la hoja.
    assert_eq!(w.pool(&short), Err(MempoolError::BadSignature));
    assert!(w.block(vec![short]).is_none());
    assert_eq!(w.pool(&tx), Ok(()));
    assert!(w.block(vec![tx]).is_some(), "{}", w.last_err);

    // Estado viejo revocado: el otro cobra enseguida con el secreto.
    let (mut tx, spent) = unsigned(&coins[1..], 0, u32::MAX);
    sign(
        &mut tx,
        0,
        &spent,
        &revoked,
        &p_rev,
        Some(secret),
        &[(0, &other)],
    );
    assert_eq!(w.pool(&tx), Ok(()));
    assert!(w.block(vec![tx]).is_some(), "{}", w.last_err);
}

#[test]
fn la_plantilla_cuenta_el_costo_por_firma() {
    let mut w = World::new();
    let ks: Vec<_> = (0..12).map(key).collect();
    let pks: Vec<_> = ks.iter().map(|k| k.public()).collect();
    let p = multisig(12, &pks).unwrap();
    let coins = w.fund(single_commitment(&Leaf::Policy(p.clone())), 2);
    // Dos entradas 12-de-12 en una tx: 24 firmas en menos bytes que 24 entradas 0x01.
    let (mut tx, spent) = unsigned(&coins, 0, u32::MAX);
    let who: Vec<(usize, &hybrid::SecretKey)> = ks.iter().enumerate().collect();
    for i in 0..2 {
        sign(&mut tx, i, &spent, &p, &[], None, &who);
    }
    let bytes = tx.to_bytes().len();
    let cost = usize::try_from(tx_cost(&tx)).unwrap();
    assert!(cost > bytes, "{cost} vs {bytes}");
    let mut mp = Mempool::new(50_000_000);
    mp.accept(tx.clone(), w.c.state(), &accept_ctx(&w.c))
        .unwrap();
    let base = accept_ctx(&w.c).base_fee;
    assert!(
        mp.select(cost - 1, base).is_empty(),
        "entra por bytes pero no por costo"
    );
    assert_eq!(mp.select(cost, base), vec![tx.clone()]);
    assert!(w.block(vec![tx]).is_some(), "{}", w.last_err);
}
