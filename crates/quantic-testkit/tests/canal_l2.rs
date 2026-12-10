//! Canal L2 de punta a punta en regtest (L2-6, ver `docs/l2.md`), con la hoja de política 0x03:
//!
//! 1. Canal 2-de-2: el compromiso se firma **antes** de que el fondeo confirme. La tarifa base
//!    sube, y el cierre unilateral entra igual gracias al ancla y a un hijo que paga la base
//!    de los dos (paquete 1+1, L2-4). Después: `to_self_delay` y éxito del HTLC con la preimagen.
//! 2. Revocación: quien publica un estado viejo pierde su salida a manos del otro, que cobra
//!    enseguida con el secreto de revocación.
//! 3. HTLC que vence: vuelve al emisor después de `after`, nunca antes.
//! 4. Intercambio atómico con SHA-256 entre dos cadenas regtest: quien cobra en una revela la
//!    preimagen, y con ella el otro cobra en la otra.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{ChainParams, emission::subsidy, genesis::REGTEST_GENESIS_TIME};
use quantic_crypto::{hash, hybrid, ids, mldsa, schnorr};
use quantic_mempool::{Mempool, MempoolError};
use quantic_node::pool::accept_ctx;
use quantic_primitives::{Amount, Block, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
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
/// Tarifa holgada de las tx de prueba que no son el compromiso.
const FEE: u64 = 300_000;
/// Valor del ancla: > 0, porque una salida de valor 0 es un commit (C13) y no entra al UTXO.
const ANCHOR: u64 = 10_000;
const HTLC_VALUE: u64 = 1_000_000;
const TO_SELF_DELAY: u16 = 6;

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

fn coin(tx: &Transaction, vout: u32) -> Coin {
    Coin {
        op: OutPoint {
            txid: ids::txid(tx),
            vout,
        },
        out: tx.outputs[vout as usize].clone(),
    }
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
                w.cbs.push(coin(&cb, 0));
            }
        }
        w
    }

    fn height(&self) -> u64 {
        self.c.height()
    }

    fn base(&self) -> u64 {
        accept_ctx(&self.c).base_fee
    }

    /// Mina `txs` a mano (lo juzga el consenso, no la plantilla). `None` si quedó inválido.
    fn block(&mut self, txs: Vec<Transaction>) -> Option<Hash48> {
        self.t += 100;
        let tip = self.c.tip().unwrap().id;
        let h = self.height() + 1;
        let mut all = vec![coinbase(h, subsidy(h), address(&self.alice))];
        all.extend(txs);
        let b: Block = mine(self.c.params(), tip, self.t, all);
        self.process(&b)
    }

    /// Mina con la plantilla del nodo (coinbase calculada por el nodo).
    fn block_template(&mut self, txs: Vec<Transaction>) -> Option<Hash48> {
        self.t += 100;
        let b = self
            .c
            .mine_regtest_block_with(address(&self.alice), txs, self.t)
            .unwrap();
        self.process(&b)
    }

    fn process(&mut self, b: &Block) -> Option<Hash48> {
        let id = ids::block_id(&b.header);
        match self.c.process_block(b, NOW) {
            Ok(a) if a.failed.is_empty() && self.c.tip().unwrap().id == id => Some(id),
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

    /// Tx (sin minar) que paga una coinbase de alice a `n` salidas con `commitment`.
    fn funding(&mut self, commitment: Hash48, n: usize) -> Transaction {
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
        t
    }

    /// Como `funding`, minada.
    fn fund(&mut self, commitment: Hash48, n: usize) -> Vec<Coin> {
        let t = self.funding(commitment, n);
        self.block(vec![t.clone()]).expect("fondeo");
        (0..n as u32).map(|v| coin(&t, v)).collect()
    }

    /// Sube la tarifa base con bloques de ~3,6 MB (por encima del objetivo de 2 MB). Cada
    /// bloque gasta 8 monedas de una hoja de versión desconocida (válida en consenso sin firma)
    /// con ~450 KB de testigo cada una, y crea 8 monedas nuevas iguales.
    fn raise_base(&mut self, at_least: u64) {
        let leaf = Leaf::Unknown {
            version: 0x42,
            data: b"relleno".to_vec(),
        };
        let mut coins = self.fund(leaf.hash(), 8);
        while self.base() < at_least {
            let base = self.base();
            let total: u64 = coins.iter().map(|c| c.out.value.0).sum();
            let mut tx = Transaction {
                version: 1,
                inputs: coins
                    .iter()
                    .map(|c| TxIn {
                        prevout: c.op,
                        sequence: u32::MAX,
                        witness: Witness(
                            [
                                vec![leaf.encode(), Vec::new()],
                                vec![vec![0x5A; 32 * 1024]; 14],
                            ]
                            .concat(),
                        ),
                    })
                    .collect(),
                outputs: Vec::new(),
                lock_time: 0,
                extensions: Vec::new(),
            };
            tx.outputs = (0..8).map(|_| TxOut::pay(Amount(1), leaf.hash())).collect();
            let fee = base * tx.vsize() as u64 + 1_000;
            let each = (total - fee) / 8;
            for o in &mut tx.outputs {
                o.value = Amount(each);
            }
            assert!(
                self.block_template(vec![tx.clone()]).is_some(),
                "{}",
                self.last_err
            );
            coins = (0..8).map(|v| coin(&tx, v)).collect();
        }
    }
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

/// Tx sin firmar que gasta `coins` hacia `to`, dejando `FEE`.
fn sweep(coins: &[Coin], to: Hash48, lock_time: u32, sequence: u32) -> (Transaction, Vec<TxOut>) {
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
        outputs: vec![TxOut::pay(Amount(total - FEE), to)],
        lock_time,
        extensions: Vec::new(),
    };
    (tx, coins.iter().map(|c| c.out.clone()).collect())
}

/// Un canal entre A (quien cierra en estas pruebas) y B.
struct Channel {
    a: hybrid::SecretKey,
    b: hybrid::SecretKey,
    funding_leaf: PolicyLeaf,
    funding: Coin,
}

/// Un compromiso de A: sus hojas y la tx firmada por los dos.
struct Commitment {
    tx: Transaction,
    delayed: (PolicyLeaf, Vec<Hash48>),
    revoked: (PolicyLeaf, Vec<Hash48>),
    claim: (PolicyLeaf, Vec<Hash48>),
    refund: (PolicyLeaf, Vec<Hash48>),
    to_remote: PolicyLeaf,
    anchor: PolicyLeaf,
}

impl Channel {
    fn leaf_1of1(k: &hybrid::SecretKey) -> PolicyLeaf {
        multisig(1, &[k.public()]).unwrap()
    }

    /// Compromiso de A en un estado: `to_local` (A tras `to_self_delay`, o B con el secreto de
    /// revocación), `to_remote` (B), un HTLC ofrecido por A a B y el ancla de A. Paga
    /// exactamente `base · vsize` de la base vigente al firmarlo.
    fn commitment(
        &self,
        base: u64,
        revocation_hash: [u8; 32],
        payment_hash: [u8; 32],
        htlc_timeout: u32,
    ) -> Commitment {
        let (delayed, revoked) = channel_to_self(
            &self.a.public(),
            &self.b.public(),
            TO_SELF_DELAY,
            revocation_hash,
        )
        .unwrap();
        let (local_root, p_del, p_rev) = tree2(&delayed, &revoked);
        let (claim, refund) = htlc(
            &self.b.public(),
            &self.a.public(),
            (HashKind::Sha256, payment_hash),
            htlc_timeout,
        )
        .unwrap();
        let (htlc_root, p_claim, p_refund) = tree2(&claim, &refund);
        let to_remote = Self::leaf_1of1(&self.b);
        let anchor = Self::leaf_1of1(&self.a);
        let v = self.funding.out.value.0;
        let build = |fee: u64| {
            let remote = v / 2;
            let mut tx = Transaction {
                version: 1,
                inputs: vec![TxIn {
                    prevout: self.funding.op,
                    sequence: u32::MAX,
                    witness: Witness::default(),
                }],
                outputs: vec![
                    TxOut::pay(Amount(v - remote - HTLC_VALUE - ANCHOR - fee), local_root),
                    TxOut::pay(
                        Amount(remote),
                        single_commitment(&Leaf::Policy(to_remote.clone())),
                    ),
                    TxOut::pay(Amount(HTLC_VALUE), htlc_root),
                    TxOut::pay(
                        Amount(ANCHOR),
                        single_commitment(&Leaf::Policy(anchor.clone())),
                    ),
                ],
                lock_time: 0,
                extensions: Vec::new(),
            };
            let spent = [self.funding.out.clone()];
            sign(
                &mut tx,
                0,
                &spent,
                &self.funding_leaf,
                &[],
                None,
                &[(0, &self.a), (1, &self.b)],
            );
            tx
        };
        // El vsize no depende de los montos: se firma una vez para medirlo y otra con la tarifa.
        let vs = build(0).vsize() as u64;
        let tx = build(base * vs);
        assert_eq!(tx.vsize() as u64, vs);
        Commitment {
            tx,
            delayed: (delayed, p_del),
            revoked: (revoked, p_rev),
            claim: (claim, p_claim),
            refund: (refund, p_refund),
            to_remote,
            anchor,
        }
    }
}

/// Abre un canal: devuelve el canal y la tx de fondeo **sin minar**.
fn open_channel(w: &mut World) -> (Channel, Transaction) {
    let (a, b) = (key(1), key(2));
    let funding_leaf = multisig(2, &[a.public(), b.public()]).unwrap();
    let ftx = w.funding(single_commitment(&Leaf::Policy(funding_leaf.clone())), 1);
    let ch = Channel {
        a,
        b,
        funding_leaf,
        funding: coin(&ftx, 0),
    };
    (ch, ftx)
}

#[test]
fn cierre_unilateral_con_ancla_tras_subir_la_base() {
    let mut w = World::new();
    let (ch, ftx) = open_channel(&mut w);
    let base0 = w.base();
    let preimage = [0x77; 32];
    let rev_secret = [0x31; 32];
    let htlc_timeout = (w.height() + 200) as u32;

    // 1. El compromiso se firma antes de publicar el fondeo: los dos tienen con qué cerrar.
    use quantic_consensus::validation::UtxoView as _;
    assert!(
        w.c.state().coin(&ch.funding.op).is_none(),
        "fondeo sin confirmar"
    );
    let cm = ch.commitment(
        base0,
        hash::sha3_256(&rev_secret),
        hash::sha256(&preimage),
        htlc_timeout,
    );
    let vs = cm.tx.vsize() as u64;
    assert!(w.block(vec![ftx]).is_some(), "{}", w.last_err);

    // 2. La base sube por encima de lo que paga el compromiso.
    w.raise_base(base0 + 3);
    let base = w.base();
    assert!(base > base0);
    let fee_c = ch.funding.out.value.0 - cm.tx.outputs.iter().map(|o| o.value.0).sum::<u64>();
    assert!(
        fee_c < base * vs,
        "el compromiso quedó por debajo de la base"
    );

    // Solo: ni la mempool ni un bloque lo aceptan.
    assert_eq!(w.pool(&cm.tx), Err(MempoolError::LowFee));
    assert!(w.block(vec![cm.tx.clone()]).is_none());

    // 3. Cierre unilateral: A gasta el ancla con un hijo que paga la base de los dos, más una
    // moneda propia ya confirmada para tener con qué.
    let extra = w.fund(address(&w.alice), 1).remove(0);
    let anchor = coin(&cm.tx, 3);
    let mut child = Transaction {
        version: 1,
        inputs: vec![
            TxIn {
                prevout: anchor.op,
                sequence: u32::MAX,
                witness: Witness::default(),
            },
            TxIn {
                prevout: extra.op,
                sequence: u32::MAX,
                witness: Witness::default(),
            },
        ],
        outputs: vec![TxOut::pay(Amount(1), address(&w.alice))],
        lock_time: 0,
        extensions: Vec::new(),
    };
    let child_fee = (base + 10) * (vs + 8_000);
    child.outputs[0].value = Amount(ANCHOR + extra.out.value.0 - child_fee);
    let spent = [anchor.out.clone(), extra.out.clone()];
    sign(&mut child, 0, &spent, &cm.anchor, &[], None, &[(0, &ch.a)]);
    sign_input(&mut child, 1, &spent, &w.alice).unwrap();
    assert!(child.vsize() as u64 <= 8_000);

    let mut mp = Mempool::new(50_000_000);
    mp.accept_package(cm.tx.clone(), child.clone(), w.c.state(), &accept_ctx(&w.c))
        .unwrap();
    let selected = mp.select(usize::MAX, base);
    assert_eq!(selected, vec![cm.tx.clone(), child.clone()]);
    assert!(w.block_template(selected).is_some(), "{}", w.last_err);
    let closed_at = w.height();

    // 4. to_self_delay: A espera TO_SELF_DELAY bloques para cobrar su parte.
    let local = coin(&cm.tx, 0);
    let (mut spend_local, s) = sweep(
        std::slice::from_ref(&local),
        address(&w.alice),
        0,
        u32::from(TO_SELF_DELAY),
    );
    sign(
        &mut spend_local,
        0,
        &s,
        &cm.delayed.0,
        &cm.delayed.1,
        None,
        &[(0, &ch.a)],
    );
    while w.height() < closed_at + u64::from(TO_SELF_DELAY) - 1 {
        assert_eq!(w.pool(&spend_local), Err(MempoolError::SequenceLock));
        assert!(w.block(vec![spend_local.clone()]).is_none());
        w.block(Vec::new()).unwrap();
    }
    assert_eq!(w.pool(&spend_local), Ok(()));

    // 5. B cobra su parte enseguida, y el HTLC con la preimagen (antes del vencimiento).
    let (mut spend_remote, s) = sweep(&[coin(&cm.tx, 1)], address(&test_keys(1)), 0, u32::MAX);
    sign(
        &mut spend_remote,
        0,
        &s,
        &cm.to_remote,
        &[],
        None,
        &[(0, &ch.b)],
    );
    let htlc_out = coin(&cm.tx, 2);
    let (mut wrong, s) = sweep(
        std::slice::from_ref(&htlc_out),
        address(&test_keys(1)),
        0,
        u32::MAX,
    );
    sign(
        &mut wrong,
        0,
        &s,
        &cm.claim.0,
        &cm.claim.1,
        Some([0x78; 32]),
        &[(0, &ch.b)],
    );
    assert!(w.pool(&wrong).is_err(), "preimagen equivocada");
    let (mut success, s) = sweep(&[htlc_out], address(&test_keys(1)), 0, u32::MAX);
    sign(
        &mut success,
        0,
        &s,
        &cm.claim.0,
        &cm.claim.1,
        Some(preimage),
        &[(0, &ch.b)],
    );
    assert_eq!(w.pool(&success), Ok(()));
    assert!(
        w.block(vec![spend_local, spend_remote, success]).is_some(),
        "{}",
        w.last_err
    );
}

#[test]
fn publicar_un_estado_revocado_lo_pierde_todo() {
    let mut w = World::new();
    let (ch, ftx) = open_channel(&mut w);
    assert!(w.block(vec![ftx]).is_some());
    let base = w.base();
    let timeout = (w.height() + 200) as u32;
    let (s1, s2) = ([0x01; 32], [0x02; 32]);
    let pay = hash::sha256(&[0x55; 32]);
    let old = ch.commitment(base, hash::sha3_256(&s1), pay, timeout);
    // Estado 2: A le entrega a B el secreto de revocación del estado 1.
    let new = ch.commitment(base, hash::sha3_256(&s2), pay, timeout);
    assert_ne!(old.revoked.0, new.revoked.0);
    let revealed_to_b = s1;

    // A hace trampa y publica el estado 1. Un compromiso paga la base justa y nada de propina:
    // solo no se retransmite (se publica con su ancla, como en el cierre unilateral); acá lo
    // mete un minero.
    assert_eq!(w.pool(&old.tx), Err(MempoolError::LowTip));
    assert!(w.block(vec![old.tx.clone()]).is_some(), "{}", w.last_err);
    let local = coin(&old.tx, 0);

    // El secreto del estado 2 no abre el estado 1.
    let (mut bad, s) = sweep(
        std::slice::from_ref(&local),
        address(&test_keys(1)),
        0,
        u32::MAX,
    );
    sign(
        &mut bad,
        0,
        &s,
        &old.revoked.0,
        &old.revoked.1,
        Some(s2),
        &[(0, &ch.b)],
    );
    assert!(w.pool(&bad).is_err());

    // B cobra enseguida, sin esperar to_self_delay.
    let (mut punish, s) = sweep(
        std::slice::from_ref(&local),
        address(&test_keys(1)),
        0,
        u32::MAX,
    );
    sign(
        &mut punish,
        0,
        &s,
        &old.revoked.0,
        &old.revoked.1,
        Some(revealed_to_b),
        &[(0, &ch.b)],
    );
    assert_eq!(w.pool(&punish), Ok(()));
    assert!(w.block(vec![punish]).is_some(), "{}", w.last_err);

    // Cuando A llega a su to_self_delay, la moneda ya no está.
    let (mut late, s) = sweep(
        std::slice::from_ref(&local),
        address(&w.alice),
        0,
        u32::from(TO_SELF_DELAY),
    );
    sign(
        &mut late,
        0,
        &s,
        &old.delayed.0,
        &old.delayed.1,
        None,
        &[(0, &ch.a)],
    );
    for _ in 0..TO_SELF_DELAY {
        w.block(Vec::new()).unwrap();
    }
    assert_eq!(w.pool(&late), Err(MempoolError::MissingInput));
    assert!(w.block(vec![late]).is_none());
}

#[test]
fn htlc_vencido_vuelve_al_emisor() {
    let mut w = World::new();
    let (ch, ftx) = open_channel(&mut w);
    assert!(w.block(vec![ftx]).is_some());
    let timeout = (w.height() + 12) as u32;
    let cm = ch.commitment(
        w.base(),
        hash::sha3_256(&[9; 32]),
        hash::sha256(&[0x66; 32]),
        timeout,
    );
    assert!(w.block(vec![cm.tx.clone()]).is_some(), "{}", w.last_err);

    // A recupera el HTLC con after(timeout): antes, la tx no es final.
    let (mut refund, s) = sweep(&[coin(&cm.tx, 2)], address(&w.alice), timeout, 0);
    sign(
        &mut refund,
        0,
        &s,
        &cm.refund.0,
        &cm.refund.1,
        None,
        &[(0, &ch.a)],
    );
    while w.height() < u64::from(timeout) {
        assert_eq!(w.pool(&refund), Err(MempoolError::NonFinal));
        assert!(w.block(vec![refund.clone()]).is_none());
        w.block(Vec::new()).unwrap();
    }
    assert_eq!(w.pool(&refund), Ok(()));
    assert!(w.block(vec![refund]).is_some(), "{}", w.last_err);
}

#[test]
fn intercambio_atomico_sha256_entre_dos_cadenas() {
    // Dos cadenas regtest independientes: X (alice tiene) e Y (bob tiene).
    let mut x = World::new();
    let mut y = World::new();
    let (alice, bob) = (key(10), key(11));
    let secret = [0xA5; 32];
    let h = hash::sha256(&secret);
    let to_alice = address(&test_keys(2));
    let to_bob = address(&test_keys(3));

    // Alice bloquea en X para Bob con el vencimiento largo; Bob, en Y para Alice con el corto.
    let tx_timeout = (x.height() + 40) as u32;
    let ty_timeout = (y.height() + 20) as u32;
    let (x_claim, x_refund) = htlc(
        &bob.public(),
        &alice.public(),
        (HashKind::Sha256, h),
        tx_timeout,
    )
    .unwrap();
    let (x_root, px_claim, _) = tree2(&x_claim, &x_refund);
    let (y_claim, y_refund) = htlc(
        &alice.public(),
        &bob.public(),
        (HashKind::Sha256, h),
        ty_timeout,
    )
    .unwrap();
    let (y_root, py_claim, py_refund) = tree2(&y_claim, &y_refund);
    let x_lock = x.fund(x_root, 1).remove(0);
    let y_lock = y.fund(y_root, 1).remove(0);

    // Bob no puede recuperar lo suyo en Y antes de su vencimiento.
    let (mut bob_refund, s) = sweep(std::slice::from_ref(&y_lock), to_bob, ty_timeout, 0);
    sign(
        &mut bob_refund,
        0,
        &s,
        &y_refund,
        &py_refund,
        None,
        &[(0, &bob)],
    );
    assert_eq!(y.pool(&bob_refund), Err(MempoolError::NonFinal));

    // Alice cobra en Y y, al hacerlo, publica la preimagen.
    let (mut alice_claim, s) = sweep(std::slice::from_ref(&y_lock), to_alice, 0, u32::MAX);
    sign(
        &mut alice_claim,
        0,
        &s,
        &y_claim,
        &py_claim,
        Some(secret),
        &[(0, &alice)],
    );
    let yid = y.block(vec![alice_claim]).expect("alice cobra en Y");

    // Bob lee el bloque de Y, saca la preimagen del testigo y cobra en X.
    let yb = y.c.block(&yid).unwrap().unwrap();
    let seen = yb
        .txs
        .iter()
        .find(|t| t.inputs.iter().any(|i| i.prevout == y_lock.op))
        .unwrap();
    let learned: [u8; 32] = seen.inputs[0].witness.0[2].clone().try_into().unwrap();
    assert_eq!(hash::sha256(&learned), h);
    let (mut bob_claim, s) = sweep(std::slice::from_ref(&x_lock), to_bob, 0, u32::MAX);
    sign(
        &mut bob_claim,
        0,
        &s,
        &x_claim,
        &px_claim,
        Some(learned),
        &[(0, &bob)],
    );
    assert_eq!(x.pool(&bob_claim), Ok(()));
    assert!(x.block(vec![bob_claim]).is_some(), "{}", x.last_err);
}
