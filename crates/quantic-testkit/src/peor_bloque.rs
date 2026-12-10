//! Peor bloque por verificación de firmas: el que mete más firmas ML-DSA-87 en el tamaño
//! máximo. Lo usan la prueba `peor_bloque` (con firmas de relleno: solo cuenta) y el benchmark
//! `peor_bloque` (con firmas reales: mide).
//!
//! - **Hoja 0x01:** entradas de hoja sola (prueba vacía, el mínimo posible), muchas por tx para
//!   repartir el costo fijo de la tx.
//! - **Hoja 0x03:** 12-de-12 (el máximo de firmas por entrada), hoja sola, varias por tx.
use std::collections::HashMap;

use quantic_consensus::validation::{Coin, UtxoView};
use quantic_crypto::{hybrid, ids, mldsa, schnorr};
use quantic_primitives::{
    Amount, Block, BlockHeader, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_script::{
    Leaf,
    leaf::{PolicyLeaf, policy_key_hash},
    sighash::sighash,
};

use crate::coinbase;

/// Tipo de entrada con que se llena el bloque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hoja {
    /// Hoja 0x01: una firma por entrada.
    Hibrida,
    /// Hoja 0x03 12-de-12: doce firmas por entrada.
    Politica12,
}

impl Hoja {
    /// Firmas ML-DSA-87 por entrada.
    pub fn firmas_por_entrada(self) -> usize {
        match self {
            Hoja::Hibrida => 1,
            Hoja::Politica12 => 12,
        }
    }
}

/// Bloque armado, con el UTXO que gasta.
pub struct PeorBloque {
    pub block: Block,
    pub utxos: Utxos,
    pub entradas: usize,
    pub firmas: usize,
}

/// UTXO en memoria.
pub struct Utxos(pub HashMap<OutPoint, Coin>);

impl UtxoView for Utxos {
    fn coin(&self, op: &OutPoint) -> Option<Coin> {
        self.0.get(op).cloned()
    }
}

fn llaves(n: u8) -> Vec<hybrid::SecretKey> {
    (0..n)
        .map(|i| hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[i + 1; 32]).unwrap(),
            mldsa: mldsa::SecretKey::from_seed(&[i + 100; 32]),
        })
        .collect()
}

struct Plan {
    leaf: Leaf,
    keys: Vec<hybrid::SecretKey>,
}

impl Plan {
    fn new(h: Hoja) -> Self {
        match h {
            Hoja::Hibrida => {
                let keys = llaves(1);
                Self {
                    leaf: Leaf::Hybrid(keys[0].public()),
                    keys,
                }
            }
            Hoja::Politica12 => {
                let keys = llaves(12);
                Self {
                    leaf: Leaf::Policy(PolicyLeaf {
                        k: 12,
                        keys: keys.iter().map(|k| policy_key_hash(&k.public())).collect(),
                        after: None,
                        older: None,
                        hashlock: None,
                    }),
                    keys,
                }
            }
        }
    }

    /// Testigo; con `msg = None`, firmas de relleno del largo correcto.
    fn witness(&self, msg: Option<&Hash48>) -> Witness {
        let sign = |k: &hybrid::SecretKey| match msg {
            Some(m) => k.sign(&m.0).unwrap(),
            None => hybrid::HybridSignature {
                schnorr: [0; schnorr::SIG_LEN],
                mldsa: vec![0; mldsa::SIG_LEN],
            },
        };
        match &self.leaf {
            Leaf::Policy(_) => {
                let mut items = vec![
                    self.leaf.encode(),
                    vec![],
                    vec![],
                    0x0FFFu16.to_le_bytes().to_vec(),
                ];
                for k in &self.keys {
                    let s = sign(k);
                    let pk = k.public();
                    items.push([&pk.schnorr[..], &pk.mldsa, &s.schnorr, &s.mldsa].concat());
                }
                Witness(items)
            }
            _ => {
                let s = sign(&self.keys[0]);
                Witness(vec![
                    self.leaf.encode(),
                    vec![],
                    [&s.schnorr[..], &s.mldsa].concat(),
                ])
            }
        }
    }
}

/// Arma el peor bloque de `hoja` de hasta `max_bytes`. Con `firmar = false` las firmas son de
/// relleno (el bloque no es válido, pero tiene el tamaño exacto). El bloque de 0x03 llena con
/// entradas 12-de-12 y completa el hueco final con entradas 0x01: es el que más firmas mete.
/// Con `costo`, cada tx tiene que cumplir además `max(bytes, firmas × costo) ≤ resto` (la
/// regla de costo por firma): así se arma el peor bloque que la regla todavía deja pasar.
pub fn peor_bloque(
    hoja: Hoja,
    height: u64,
    bits: u32,
    max_bytes: u64,
    firmar: bool,
    costo: Option<u64>,
) -> PeorBloque {
    let plans: Vec<(Plan, usize, usize)> = match hoja {
        Hoja::Hibrida => vec![(Plan::new(Hoja::Hibrida), 108, 1)],
        Hoja::Politica12 => vec![
            (Plan::new(Hoja::Politica12), 9, 12),
            (Plan::new(Hoja::Hibrida), 108, 1),
        ],
    };
    let prev_val = 1_000_000_000u64;
    let mut next = 0u32;
    let mut utxos = HashMap::new();
    let mut make_tx = |plan: &Plan, n: usize, utxos: &mut HashMap<OutPoint, Coin>, commit: bool| {
        let to = plan.leaf.hash();
        let ops: Vec<OutPoint> = (0..n)
            .map(|j| OutPoint {
                txid: quantic_crypto::hash::sha3_384(&(next + j as u32).to_le_bytes()),
                vout: 0,
            })
            .collect();
        let prev = TxOut::pay(Amount(prev_val), to);
        let mut tx = Transaction {
            version: 1,
            inputs: ops
                .iter()
                .map(|op| TxIn {
                    prevout: *op,
                    sequence: u32::MAX,
                    witness: plan.witness(None),
                })
                .collect(),
            outputs: vec![TxOut::pay(Amount(prev_val * n as u64 - 10_000_000), to)],
            lock_time: 0,
            extensions: Vec::new(),
        };
        if commit {
            next += n as u32;
            let spent = vec![prev.clone(); n];
            if firmar {
                let lh = plan.leaf.hash();
                for i in 0..n {
                    let m = sighash(&tx, i as u32, &spent, &lh);
                    tx.inputs[i].witness = plan.witness(Some(&m));
                }
            }
            for op in ops {
                utxos.insert(
                    op,
                    Coin {
                        out: prev.clone(),
                        height: 1,
                        coinbase: false,
                    },
                );
            }
        }
        tx
    };
    let header = BlockHeader {
        version: 1,
        prev_block: Hash48::ZERO,
        merkle_root: Hash48::ZERO,
        witness_root: Hash48::ZERO,
        time: 1,
        bits,
        nonce: 0,
    };
    let cb = coinbase(height, 1, plans[0].0.leaf.hash());
    // Encabezado, aux_pow, contador de tx (hasta 3 bytes) y coinbase.
    let mut used = Block {
        header: header.clone(),
        aux_pow: None,
        txs: vec![],
    }
    .to_bytes()
    .len() as u64
        + 2
        + cb.to_bytes().len() as u64;
    let mut txs = vec![cb];
    let weight = |tx: &Transaction, sigs: usize| -> u64 {
        let b = tx.to_bytes().len() as u64;
        costo.map_or(b, |c| b.max(sigs as u64 * c))
    };
    for (plan, cap, per) in &plans {
        let len1 = make_tx(plan, 1, &mut utxos, false).to_bytes().len() as u64;
        let per_input = make_tx(plan, 2, &mut utxos, false).to_bytes().len() as u64 - len1;
        let fixed = len1 - per_input;
        loop {
            let room = max_bytes.saturating_sub(used);
            let mut n = (room.saturating_sub(fixed) / per_input).min(*cap as u64) as usize;
            while n > 0 && weight(&make_tx(plan, n, &mut utxos, false), n * per) > room {
                n -= 1;
            }
            if n == 0 {
                break;
            }
            let tx = make_tx(plan, n, &mut utxos, true);
            used += weight(&tx, n * per);
            txs.push(tx);
        }
    }
    let per_tx = |t: &Transaction| -> usize {
        t.inputs
            .iter()
            .map(
                |i| match i.witness.0.first().and_then(|l| Leaf::decode(l)) {
                    Some(Leaf::Policy(p)) => usize::from(p.k),
                    Some(Leaf::Hybrid(_)) => 1,
                    _ => 0,
                },
            )
            .sum()
    };
    let entradas = txs.iter().skip(1).map(|t| t.inputs.len()).sum();
    let firmas = txs.iter().skip(1).map(per_tx).sum();
    let mut block = Block {
        header,
        aux_pow: None,
        txs,
    };
    block.header.merkle_root = ids::tx_merkle_root(&block);
    block.header.witness_root = ids::witness_merkle_root(&block);
    assert!(block.to_bytes().len() as u64 <= max_bytes);
    PeorBloque {
        block,
        utxos: Utxos(utxos),
        entradas,
        firmas,
    }
}
