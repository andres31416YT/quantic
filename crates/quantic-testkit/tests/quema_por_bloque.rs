//! Quema de la tarifa base por bloque (C10, L2-4) sobre la cadena real: una tx pre-firmada que
//! paga menos que la base entra si su hijo (o el minero) cubre la diferencia; lo quemado es
//! `base · Σ vsize` exacto; y con bloques donde todas pagan, el resultado es idéntico a cobrar
//! tx por tx.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::{collections::HashMap, sync::Arc};

use quantic_chainstate::Chain;
use quantic_consensus::{
    ChainParams,
    emission::subsidy,
    genesis::REGTEST_GENESIS_TIME,
    validation::{BlockContext, Coin as UCoin, ConnectSummary, UtxoView, connect_block},
};
use quantic_crypto::ids;
use quantic_mempool::{Mempool, MempoolError};
use quantic_node::pool::{accept_ctx, update_mempool};
use quantic_primitives::{
    Amount, Block, BlockHeader, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_script::Leaf;
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::{
    AccountKeys,
    builder::{commitment as address, sign_input},
};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;

// ------------------------------------------------ propiedad: igual que tx por tx

struct View(HashMap<OutPoint, UCoin>);
impl UtxoView for View {
    fn coin(&self, op: &OutPoint) -> Option<UCoin> {
        self.0.get(op).cloned()
    }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Lo que daba el consenso antes de L2-4: cada tx paga su base; se suma tx por tx.
fn per_tx_reference(b: &Block, view: &View, base: u64) -> Option<(u64, u64)> {
    let mut burned = 0u64;
    let mut tips = 0u64;
    for tx in b.txs.iter().skip(1) {
        let in_sum: u64 = tx
            .inputs
            .iter()
            .map(|i| view.0[&i.prevout].out.value.0)
            .sum();
        let out_sum: u64 = tx.outputs.iter().map(|o| o.value.0).sum();
        let (bb, tt) =
            quantic_consensus::fees::split_fee(in_sum - out_sum, tx.vsize() as u64, base)?;
        burned += bb;
        tips += tt;
    }
    Some((burned, tips))
}

#[test]
fn si_todas_pagan_la_base_el_resultado_es_identico() {
    // Gastos de una hoja de versión desconocida (válidos en consenso sin firma): bloques
    // aleatorios rápidos de armar.
    let leaf = Leaf::Unknown {
        version: 0x42,
        data: b"L2-4".to_vec(),
    };
    let params = ChainParams::regtest();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for round in 0..300u64 {
        let base = 1 + rng.below(50);
        let n = rng.below(20) as usize;
        let mut view = View(HashMap::new());
        let mut txs = vec![coinbase(1_000, 1, Hash48([3; 48]))];
        for t in 0..n {
            let n_in = 1 + rng.below(3) as usize;
            let mut inputs = Vec::new();
            let mut in_sum = 0;
            for k in 0..n_in {
                let op = OutPoint {
                    txid: quantic_crypto::hash::sha3_384(
                        &[round, t as u64, k as u64].map(u64::to_le_bytes).concat(),
                    ),
                    vout: 0,
                };
                let v = 10_000_000 + rng.below(1_000_000_000);
                in_sum += v;
                view.0.insert(
                    op,
                    UCoin {
                        out: TxOut::pay(Amount(v), leaf.hash()),
                        height: 1,
                        coinbase: false,
                    },
                );
                inputs.push(TxIn {
                    prevout: op,
                    sequence: u32::MAX,
                    witness: Witness(vec![leaf.encode()]),
                });
            }
            let n_out = 1 + rng.below(4) as usize;
            let mut tx = Transaction {
                version: 1,
                inputs,
                outputs: (0..n_out)
                    .map(|_| TxOut::pay(Amount(1), Hash48([4; 48])))
                    .collect(),
                lock_time: 0,
                extensions: Vec::new(),
            };
            // Tarifa = base · vsize + propina aleatoria.
            let fee = base * tx.vsize() as u64 + rng.below(100_000);
            tx.outputs[0].value = Amount(in_sum - fee - (n_out as u64 - 1));
            txs.push(tx);
        }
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
        let ctx = BlockContext {
            params: &params,
            height: 1_000,
            median_time_past: 0,
            now: 2,
            expected_bits: params.pow_limit_bits,
            base_fee: base,
            size_limits: (params.max_block_bytes, params.max_block_bytes),
            emergency: false,
            commits: None,
            mtp: None,
        };
        let got: ConnectSummary = connect_block(&b, &view, &ctx).unwrap();
        let (burned, tips) = per_tx_reference(&b, &view, base).unwrap();
        assert_eq!((got.burned, got.tips), (burned, tips), "ronda {round}");
        assert_eq!(
            got.spent.len(),
            b.txs.iter().skip(1).map(|t| t.inputs.len()).sum::<usize>()
        );
    }
}

// ------------------------------------------------ cadena real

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
    cbs: Vec<Coin>,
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
        update_mempool(&mut w.c, &mut w.mp);
        w
    }

    fn base(&self) -> u64 {
        accept_ctx(&self.c).base_fee
    }

    fn block(&mut self, txs: Vec<Transaction>) -> Option<Hash48> {
        let tip = self.c.tip().unwrap().id;
        self.block_on(tip, txs)
    }

    /// Mina a mano (así lo juzga el consenso, no la plantilla). `None` si quedó inválido.
    fn block_on(&mut self, prev: Hash48, txs: Vec<Transaction>) -> Option<Hash48> {
        self.t += 100;
        let h = self.c.entry(&prev).unwrap().height + 1;
        let mut all = vec![coinbase(h, subsidy(h), address(&self.alice))];
        all.extend(txs);
        let b = mine(self.c.params(), prev, self.t, all);
        match self.c.process_block(&b, NOW) {
            Ok(a) if a.failed.is_empty() => Some(ids::block_id(&b.header)),
            _ => None,
        }
    }
}

/// Gasta `coin` de alice hacia alice dejando `fee` de tarifa.
fn pay(keys: &AccountKeys, coin: &Coin, fee: u64) -> Transaction {
    let mut t = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: coin.op,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(coin.out.value.0 - fee), address(keys))],
        lock_time: 0,
        extensions: Vec::new(),
    };
    sign_input(&mut t, 0, std::slice::from_ref(&coin.out), keys).unwrap();
    t
}

fn out0(t: &Transaction) -> Coin {
    Coin {
        op: OutPoint {
            txid: ids::txid(t),
            vout: 0,
        },
        out: t.outputs[0].clone(),
    }
}

#[test]
fn padre_en_cero_y_un_hijo_que_paga_los_dos() {
    let mut w = World::new();
    let base = w.base();
    let parent = pay(&w.alice, &w.cbs[0], 0);
    let pvs = parent.vsize() as u64;
    // El hijo paga su base, la del padre y una propina.
    let child_fee = (base + 5) * (pvs + 2_000);
    let child = pay(&w.alice, &out0(&parent), child_fee);
    let total_vs = pvs + child.vsize() as u64;
    assert!(child_fee >= base * total_vs);

    // El padre solo: rechazado en la mempool, sin castigo, y nunca sale en una plantilla.
    let e =
        w.mp.accept(parent.clone(), w.c.state(), &accept_ctx(&w.c))
            .unwrap_err();
    assert_eq!(e, MempoolError::LowFee);
    assert!(!e.is_consensus_invalid());
    // Y solo en un bloque: el total no cubre la base.
    assert!(w.block(vec![parent.clone()]).is_none(), "padre solo");

    // Como paquete: entra, y la plantilla los mete juntos.
    w.mp.accept_package(
        parent.clone(),
        child.clone(),
        w.c.state(),
        &accept_ctx(&w.c),
    )
    .unwrap();
    assert_eq!(
        w.mp.select(usize::MAX, base),
        vec![parent.clone(), child.clone()]
    );
    let b =
        w.c.mine_regtest_block_with(address(&w.alice), w.mp.select(usize::MAX, base), w.t + 100)
            .unwrap();
    w.t += 100;
    assert_eq!(b.txs.len(), 3);
    let a = w.c.process_block(&b, NOW).unwrap();
    assert!(a.failed.is_empty());
    update_mempool(&mut w.c, &mut w.mp);
    assert!(w.mp.is_empty());
}

#[test]
fn bloque_cuyo_total_no_cubre_la_base() {
    let mut w = World::new();
    let base = w.base();
    let parent = pay(&w.alice, &w.cbs[0], 0);
    let pvs = parent.vsize() as u64;
    // El hijo paga su propia base y le falta 1 quanta para la del padre.
    let child = pay(&w.alice, &out0(&parent), 0);
    let cvs = child.vsize() as u64;
    let child = pay(&w.alice, &out0(&parent), base * (pvs + cvs) - 1);
    assert_eq!(child.vsize() as u64, cvs);
    assert!(w.block(vec![parent.clone(), child]).is_none());
    // Con 1 quanta más, vale.
    let child = pay(&w.alice, &out0(&parent), base * (pvs + cvs));
    assert!(w.block(vec![parent, child]).is_some());
}

#[test]
fn el_minero_puede_cubrir_con_propinas_de_otra_tx() {
    let mut w = World::new();
    let base = w.base();
    let parent = pay(&w.alice, &w.cbs[0], 0);
    let pvs = parent.vsize() as u64;
    // Otra tx del bloque, sin relación, paga propina de sobra.
    let rich = pay(&w.alice, &w.cbs[1], base * (pvs + 3_000));
    assert!(w.block(vec![parent, rich]).is_some());
}

#[test]
fn reorganizacion_que_separa_padre_e_hijo() {
    let mut w = World::new();
    let base = w.base();
    let parent = pay(&w.alice, &w.cbs[0], 0);
    let pvs = parent.vsize() as u64;
    let child = pay(&w.alice, &out0(&parent), (base + 2) * (pvs + 2_000));
    let fork = w.c.tip().unwrap().id;
    // Rama A: padre e hijo juntos.
    let a1 = w.block(vec![parent.clone(), child.clone()]).unwrap();
    assert_eq!(w.c.tip().unwrap().id, a1);
    // Rama B, más larga: el padre lo paga el minero con la propina de otra tx; el hijo, un
    // bloque después.
    let rich = pay(&w.alice, &w.cbs[1], base * (pvs + 3_000));
    let b1 = w
        .block_on(fork, vec![parent.clone(), rich.clone()])
        .unwrap();
    assert_eq!(w.c.tip().unwrap().id, a1, "empate: sigue A");
    let b2 = w.block_on(b1, vec![child.clone()]).unwrap();
    assert_eq!(w.c.tip().unwrap().id, b2, "reorganizó a la rama B");
    update_mempool(&mut w.c, &mut w.mp);
    assert!(w.mp.is_empty(), "padre e hijo confirmados en B");
    // Y de vuelta a A, más larga: padre e hijo otra vez juntos.
    let a2 = w.block_on(a1, Vec::new()).unwrap();
    let a3 = w.block_on(a2, Vec::new()).unwrap();
    assert_eq!(w.c.tip().unwrap().id, a3, "volvió a A");
    update_mempool(&mut w.c, &mut w.mp);
    // Solo vuelve `rich`, que estaba en B y no en A.
    assert_eq!(w.mp.len(), 1);
    assert!(w.mp.get(&ids::txid(&rich)).is_some());
}

#[test]
fn reorganizacion_que_deshace_padre_e_hijo_los_devuelve_como_paquete() {
    let mut w = World::new();
    let base = w.base();
    let parent = pay(&w.alice, &w.cbs[0], 0);
    let pvs = parent.vsize() as u64;
    let child = pay(&w.alice, &out0(&parent), (base + 2) * (pvs + 2_000));
    let fork = w.c.tip().unwrap().id;
    let a1 = w.block(vec![parent.clone(), child.clone()]).unwrap();
    update_mempool(&mut w.c, &mut w.mp);
    // Rama C, más larga, sin ellos.
    let c1 = w.block_on(fork, Vec::new()).unwrap();
    let c2 = w.block_on(c1, Vec::new()).unwrap();
    assert_ne!(w.c.tip().unwrap().id, a1);
    assert_eq!(w.c.tip().unwrap().id, c2);
    update_mempool(&mut w.c, &mut w.mp);
    // Vuelven los dos, como paquete: el padre solo no habría entrado.
    assert_eq!(w.mp.len(), 2);
    assert_eq!(w.mp.select(usize::MAX, base), vec![parent, child]);
}
