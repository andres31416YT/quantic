//! Bloqueos por tiempo (L2-1) sobre la cadena real: `lock_time` absoluto (altura y MTP) y
//! `sequence` relativo (bloques y unidades de 512 s), en bloques y en la mempool, con cada
//! frontera, la coinbase exenta, monedas del mismo bloque y una reorganización.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{
    ChainParams,
    emission::subsidy,
    genesis::REGTEST_GENESIS_TIME,
    timelock::{LOCKTIME_THRESHOLD, MtpLookup, SEQUENCE_DISABLE_FLAG, SEQUENCE_TYPE_FLAG},
};
use quantic_crypto::ids;
use quantic_mempool::{Mempool, MempoolError};
use quantic_node::pool::{accept_ctx, update_mempool};
use quantic_primitives::{Amount, Block, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::{
    AccountKeys,
    builder::{commitment as address, sign_input},
};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;
const FEE: u64 = 50_000;
/// Separación entre bloques antes de las pruebas de tiempo.
const STEP: u64 = 100;

#[derive(Clone)]
struct Coin {
    op: OutPoint,
    out: TxOut,
}

struct World {
    c: Chain,
    mp: Mempool,
    alice: AccountKeys,
    t: u64,
    /// Coinbases maduras de alice.
    cbs: Vec<Coin>,
    last_err: String,
}

impl World {
    fn new() -> Self {
        let c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
        let mut w = Self {
            c,
            mp: Mempool::new(50_000_000),
            alice: test_keys(0),
            t: REGTEST_GENESIS_TIME,
            cbs: Vec::new(),
            last_err: String::new(),
        };
        for _ in 0..115 {
            let id = w.block(Vec::new()).unwrap();
            let cb = w.c.block(&id).unwrap().unwrap().txs[0].clone();
            if w.cbs.len() < 15 {
                w.cbs.push(Coin {
                    op: OutPoint {
                        txid: ids::txid(&cb),
                        vout: 0,
                    },
                    out: cb.outputs[0].clone(),
                });
            }
        }
        w.c.take_events();
        w
    }

    fn height(&self) -> u64 {
        self.c.height()
    }

    /// MTP del próximo bloque (la de la punta).
    fn next_mtp(&self) -> u64 {
        let t = self.c.tip().unwrap();
        self.c.index().median_time_past(&t.id, t.height).unwrap()
    }

    /// Mina un bloque con `txs` sobre la punta, `STEP` s después del anterior. `None` si
    /// quedó inválido.
    fn block(&mut self, txs: Vec<Transaction>) -> Option<Hash48> {
        self.block_at(txs, self.t + STEP)
    }

    /// Si el minero de regtest no lo arma (valida antes de minar), se arma a mano: así el que
    /// lo rechaza es el consenso, no la plantilla.
    fn block_at(&mut self, txs: Vec<Transaction>, time: u64) -> Option<Hash48> {
        self.t = time;
        let b = match self
            .c
            .mine_regtest_block_with(address(&self.alice), txs.clone(), time)
        {
            Ok(b) => b,
            Err(_) => {
                let tip = self.c.tip().unwrap().id;
                let h = self.height() + 1;
                let mut all = vec![coinbase(h, subsidy(h), address(&self.alice))];
                all.extend(txs);
                mine(self.c.params(), tip, time, all)
            }
        };
        self.submit(&b)
    }

    /// `None` si el bloque quedó inválido; el motivo queda en `last_err`.
    fn submit(&mut self, b: &Block) -> Option<Hash48> {
        match self.c.process_block(b, NOW) {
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

    /// El último bloque se rechazó por `why`.
    fn rejected(&self, why: &str) -> bool {
        self.last_err.contains(why)
    }

    fn empty(&mut self, n: u64) {
        for _ in 0..n {
            self.block(Vec::new()).unwrap();
        }
    }

    /// Bloque sobre `prev` (otra rama).
    fn block_on(&mut self, prev: Hash48, txs: Vec<Transaction>) -> Block {
        let h = self.c.entry(&prev).unwrap().height + 1;
        self.t += STEP;
        let mut all = vec![coinbase(h, subsidy(h), address(&self.alice))];
        all.extend(txs);
        mine(self.c.params(), prev, self.t, all)
    }

    /// Prueba la tx en una copia de la mempool contra el próximo bloque.
    fn pool_check(&self, tx: &Transaction) -> Result<(), MempoolError> {
        let mut mp = Mempool::new(50_000_000);
        mp.accept(tx.clone(), self.c.state(), &accept_ctx(&self.c))
            .map(|_| ())
    }

    /// Paga `coin` a alice en `n` salidas iguales; las devuelve como monedas.
    fn split(&self, coin: &Coin, n: u64) -> (Transaction, Vec<Coin>) {
        let each = (coin.out.value.0 - FEE) / n;
        let outs = (0..n)
            .map(|_| TxOut::pay(Amount(each), address(&self.alice)))
            .collect();
        let t = spend(&self.alice, &[(coin, u32::MAX)], 0, outs);
        let id = ids::txid(&t);
        let coins = t
            .outputs
            .iter()
            .enumerate()
            .map(|(v, o)| Coin {
                op: OutPoint {
                    txid: id,
                    vout: v as u32,
                },
                out: o.clone(),
            })
            .collect();
        (t, coins)
    }
}

/// Gasta `ins` (moneda, sequence) con `lock_time`, firmado.
fn spend(
    keys: &AccountKeys,
    ins: &[(&Coin, u32)],
    lock_time: u32,
    outputs: Vec<TxOut>,
) -> Transaction {
    let mut t = Transaction {
        version: 1,
        inputs: ins
            .iter()
            .map(|(c, s)| TxIn {
                prevout: c.op,
                sequence: *s,
                witness: Witness::default(),
            })
            .collect(),
        outputs,
        lock_time,
        extensions: Vec::new(),
    };
    let spent: Vec<TxOut> = ins.iter().map(|(c, _)| c.out.clone()).collect();
    for i in 0..ins.len() {
        sign_input(&mut t, i, &spent, keys).unwrap();
    }
    t
}

/// Paga `coin` a bob con `sequence` y `lock_time`.
fn pay(w: &World, coin: &Coin, sequence: u32, lock_time: u32) -> Transaction {
    let total: u64 = coin.out.value.0;
    spend(
        &w.alice,
        &[(coin, sequence)],
        lock_time,
        vec![TxOut::pay(Amount(total - FEE), address(&test_keys(1)))],
    )
}

// -------------------------------------------------------------------------- absolutos

#[test]
fn absoluto_por_altura_frontera_en_bloque_y_mempool() {
    let mut w = World::new();
    let h = w.height(); // 115
    let locked = pay(&w, &w.cbs[0].clone(), 0, (h + 2) as u32); // final desde la altura h + 3
    // Próximo bloque h + 1: no.
    assert_eq!(w.pool_check(&locked), Err(MempoolError::NonFinal));
    assert!(w.block(vec![locked.clone()]).is_none(), "altura h + 1");
    assert!(w.rejected("NonFinal"), "{}", w.last_err);
    w.empty(1);
    // Próximo bloque h + 2 == lock_time: todavía no.
    assert_eq!(w.pool_check(&locked), Err(MempoolError::NonFinal));
    assert!(
        w.block(vec![locked.clone()]).is_none(),
        "altura == lock_time"
    );
    w.empty(1);
    // h + 3: sí.
    assert_eq!(w.pool_check(&locked), Ok(()));
    assert!(w.block(vec![locked]).is_some());
}

#[test]
fn absoluto_todas_las_entradas_finales_lo_anulan() {
    let mut w = World::new();
    let far = (w.height() + 1_000) as u32;
    let ok = pay(&w, &w.cbs[0].clone(), u32::MAX, far);
    assert_eq!(w.pool_check(&ok), Ok(()));
    let (c1, c2) = (w.cbs[1].clone(), w.cbs[2].clone());
    let mixed = spend(
        &w.alice,
        &[(&c1, u32::MAX), (&c2, u32::MAX - 1)],
        far,
        vec![TxOut::pay(
            Amount(c1.out.value.0 + c2.out.value.0 - FEE),
            address(&test_keys(1)),
        )],
    );
    assert_eq!(w.pool_check(&mixed), Err(MempoolError::NonFinal));
    assert!(w.block(vec![mixed]).is_none());
    assert!(w.rejected("NonFinal"), "{}", w.last_err);
    assert!(w.block(vec![ok]).is_some());
}

#[test]
fn absoluto_por_tiempo_usa_el_mtp_y_no_la_hora_del_bloque() {
    let mut w = World::new();
    assert!(u64::from(LOCKTIME_THRESHOLD) < REGTEST_GENESIS_TIME);
    let mtp = w.next_mtp();
    // La hora del próximo bloque (w.t + STEP) ya pasó este lock_time; el MTP no.
    let lt = mtp + 1;
    assert!(w.t + STEP > lt);
    let early = pay(&w, &w.cbs[0].clone(), 0, lt as u32);
    assert_eq!(w.pool_check(&early), Err(MempoolError::NonFinal));
    assert!(w.block(vec![early]).is_none(), "BIP-113: cuenta el MTP");
    assert!(w.rejected("NonFinal"), "{}", w.last_err);
    // lock_time == MTP: todavía no. MTP − 1: sí.
    let mtp = w.next_mtp();
    let eq = pay(&w, &w.cbs[1].clone(), 0, mtp as u32);
    assert_eq!(w.pool_check(&eq), Err(MempoolError::NonFinal));
    assert!(w.block(vec![eq]).is_none());
    assert!(w.rejected("NonFinal"), "{}", w.last_err);
    let mtp = w.next_mtp();
    let ok = pay(&w, &w.cbs[2].clone(), 0, (mtp - 1) as u32);
    assert_eq!(w.pool_check(&ok), Ok(()));
    assert!(w.block(vec![ok]).is_some());
}

#[test]
fn coinbase_exenta_aunque_su_secuencia_no_sea_final() {
    let mut w = World::new();
    let h = w.height() + 1;
    let mut cb = coinbase(h, subsidy(h), address(&w.alice));
    // lock_time == altura y sequence ≠ 0xFFFF_FFFF: una tx normal así no sería final.
    cb.inputs[0].sequence = 0;
    let tip = w.c.tip().unwrap().id;
    let b = mine(w.c.params(), tip, w.t + STEP, vec![cb]);
    assert!(w.submit(&b).is_some());
}

// -------------------------------------------------------------------------- relativos

#[test]
fn relativo_por_bloques_frontera() {
    let mut w = World::new();
    let (fund, coins) = w.split(&w.cbs[0].clone(), 2);
    w.block(vec![fund]).unwrap();
    let ch = w.height(); // altura de las monedas
    let locked = pay(&w, &coins[0], 5, 0);
    let free = pay(&w, &coins[1], SEQUENCE_DISABLE_FLAG | 5, 0);
    assert_eq!(w.pool_check(&free), Ok(()), "bit 31: sin bloqueo");
    w.empty(3); // punta ch + 3, próximo ch + 4
    assert_eq!(w.pool_check(&locked), Err(MempoolError::SequenceLock));
    assert!(w.block(vec![locked.clone()]).is_none(), "ch + 4 < ch + 5");
    assert!(w.rejected("conectar"), "{}", w.last_err);
    w.empty(1);
    assert_eq!(w.height() + 1, ch + 5);
    assert_eq!(w.pool_check(&locked), Ok(()));
    assert!(w.block(vec![locked, free]).is_some());
}

#[test]
fn relativo_por_tiempo_frontera_de_1_s_y_de_512_s() {
    let mut w = World::new();
    let (fund, coins) = w.split(&w.cbs[0].clone(), 2);
    let t0 = w.t;
    w.block(vec![fund]).unwrap();
    let ch = w.height();
    let coin_mtp =
        w.c.index()
            .median_time_past(&w.c.tip().unwrap().id, ch - 1)
            .unwrap();
    let two = pay(&w, &coins[0], SEQUENCE_TYPE_FLAG | 2, 0); // 1024 s
    let one = pay(&w, &coins[1], SEQUENCE_TYPE_FLAG | 1, 0); // 512 s
    let need = coin_mtp + 1024;
    // Horas crecientes: el MTP de la punta k es la hora del bloque k − 5. Los bloques ch + 5
    // y ch + 6 se ponen justo en `need − 1` y `need`.
    let mut times: Vec<u64> = (1..=4).map(|i| t0 + STEP + i * 10).collect();
    times.push(need - 1);
    times.push(need);
    assert!(times.windows(2).all(|p| p[0] < p[1]) && times[0] > t0 + STEP);
    for t in times {
        w.block_at(Vec::new(), t).unwrap();
    }
    for i in 0..4 {
        w.block_at(Vec::new(), need + 1 + i).unwrap();
    }
    // Punta ch + 10: MTP = hora de ch + 5 = need − 1.
    assert_eq!(w.next_mtp(), need - 1);
    assert_eq!(w.pool_check(&two), Err(MempoolError::SequenceLock), "−1 s");
    assert!(w.block_at(vec![two.clone()], need + 10).is_none());
    assert!(w.rejected("conectar"), "{}", w.last_err);
    // A 512 s menos alcanza con 1 unidad.
    assert_eq!(w.pool_check(&one), Ok(()), "1 × 512 s ya pasó");
    w.block_at(vec![one], need + 10).unwrap();
    // Punta ch + 11: MTP = need.
    assert_eq!(w.next_mtp(), need);
    assert_eq!(w.pool_check(&two), Ok(()));
    assert!(w.block_at(vec![two], need + 11).is_some());
}

#[test]
fn relativo_moneda_del_mismo_bloque() {
    let mut w = World::new();
    let (fund, coins) = w.split(&w.cbs[0].clone(), 4);
    let zero_blocks = pay(&w, &coins[0], 0, 0);
    let zero_time = pay(&w, &coins[1], SEQUENCE_TYPE_FLAG, 0);
    let one_block = pay(&w, &coins[2], 1, 0);
    let one_unit = pay(&w, &coins[3], SEQUENCE_TYPE_FLAG | 1, 0);
    assert!(
        w.block(vec![fund.clone(), one_block]).is_none(),
        "1 bloque sobre una moneda del mismo bloque"
    );
    assert!(w.rejected("conectar"), "{}", w.last_err);
    assert!(w.block(vec![fund.clone(), one_unit]).is_none(), "512 s");
    assert!(w.rejected("conectar"), "{}", w.last_err);
    assert!(
        w.block(vec![fund, zero_blocks, zero_time]).is_some(),
        "valor 0 sí"
    );
}

#[test]
fn relativo_en_la_mempool_con_el_padre_sin_confirmar() {
    let w = World::new();
    let (fund, coins) = w.split(&w.cbs[0].clone(), 2);
    let mut mp = Mempool::new(50_000_000);
    let ctx = accept_ctx(&w.c);
    mp.accept(fund, w.c.state(), &ctx).unwrap();
    // El hijo entraría, como pronto, en el mismo bloque que el padre.
    assert_eq!(
        mp.accept(pay(&w, &coins[0], 1, 0), w.c.state(), &ctx)
            .map(|_| ()),
        Err(MempoolError::SequenceLock)
    );
    assert!(
        mp.accept(pay(&w, &coins[1], 0, 0), w.c.state(), &ctx)
            .is_ok()
    );
}

#[test]
fn reorganizacion_saca_de_la_mempool_lo_que_deja_de_cumplir_el_bloqueo() {
    let mut w = World::new();
    let (fund, coins) = w.split(&w.cbs[0].clone(), 1);
    let fork = w.c.tip().unwrap().id;
    let a = w.height();
    // Rama 1: la moneda nace en a + 1.
    w.block(vec![fund.clone()]).unwrap();
    w.empty(2); // punta a + 3, próximo a + 4 = (a + 1) + 3
    let locked = pay(&w, &coins[0], 3, 0);
    let unlocked = pay(&w, &w.cbs[1].clone(), u32::MAX, 0);
    w.c.take_events();
    let ctx = accept_ctx(&w.c);
    w.mp.accept(locked.clone(), w.c.state(), &ctx).unwrap();
    w.mp.accept(unlocked.clone(), w.c.state(), &ctx).unwrap();
    // Rama 2, más larga: la misma moneda nace en a + 3.
    let mut prev = fork;
    for txs in [vec![], vec![], vec![fund], vec![]] {
        let b = w.block_on(prev, txs);
        prev = ids::block_id(&b.header);
        w.submit(&b);
    }
    assert_eq!(w.c.tip().unwrap().id, prev, "no reorganizó");
    assert_eq!(w.height(), a + 4);
    update_mempool(&mut w.c, &mut w.mp);
    // Próximo a + 5 < (a + 3) + 3.
    assert!(w.mp.get(&ids::txid(&locked)).is_none(), "debía salir");
    assert!(
        w.mp.get(&ids::txid(&unlocked)).is_some(),
        "la otra se queda"
    );
    assert_eq!(w.pool_check(&locked), Err(MempoolError::SequenceLock));
    w.empty(1);
    assert_eq!(w.pool_check(&locked), Ok(()));
}
