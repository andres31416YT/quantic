//! Bloques génesis.
//!
//! Solo **regtest** tiene génesis: es una red local, sin valor, que cada uno levanta en su
//! máquina. Mainnet y testnet no tienen génesis todavía (SUPUESTO S4): se crean en la
//! ceremonia de génesis, junto con los custodios de checkpoints, y solo con autorización
//! explícita del responsable del proyecto. Sin génesis, el nodo arranca sin cadena.
//!
//! La coinbase del génesis no entra al conjunto UTXO (como en Bitcoin): paga a un compromiso
//! sin preimagen conocida y nunca se conecta.
use quantic_crypto::{
    hash::{sha256d, tagged},
    ids,
};
use quantic_primitives::{
    Amount, Block, BlockHeader, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};

use crate::{
    emission::subsidy,
    params::{ChainParams, Network},
    pow::{meets_target, target_from_bits},
};

/// Hora del génesis de regtest (5-dic-2026 00:00 UTC). Fija para que todos los nodos regtest
/// tengan el mismo génesis.
pub const REGTEST_GENESIS_TIME: u64 = 1_796_428_800;

/// Génesis de la red, si ya está definido.
pub fn genesis(p: &ChainParams) -> Option<Block> {
    match p.network {
        Network::Regtest => Some(build(p, REGTEST_GENESIS_TIME, b"Quantic regtest")),
        // SUPUESTO S4: se definen en la ceremonia de génesis (requiere autorización explícita).
        Network::Mainnet | Network::Testnet => None,
    }
}

/// Arma y mina un génesis (dificultad mínima de la red). Determinista.
fn build(p: &ChainParams, time: u64, note: &[u8]) -> Block {
    let coinbase = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint::NULL,
            sequence: u32::MAX,
            witness: Witness(vec![note.to_vec()]),
        }],
        outputs: vec![TxOut {
            value: Amount(subsidy(0)),
            commitment: tagged(quantic_crypto::hash::tags::GENESIS, &[note]),
            reveal: None,
        }],
        lock_time: 0,
        extensions: Vec::new(),
    };
    let mut b = Block {
        header: BlockHeader {
            version: 1,
            prev_block: Hash48::ZERO,
            merkle_root: Hash48::ZERO,
            witness_root: Hash48::ZERO,
            time,
            bits: p.pow_limit_bits,
            nonce: 0,
        },
        aux_pow: None,
        txs: vec![coinbase],
    };
    b.header.merkle_root = ids::tx_merkle_root(&b);
    b.header.witness_root = ids::witness_merkle_root(&b);
    if let Some(target) = target_from_bits(b.header.bits) {
        while !meets_target(&sha256d(&b.header.to_bytes()), target) {
            b.header.nonce = b.header.nonce.wrapping_add(1);
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_regtest_tiene_genesis() {
        assert!(genesis(&ChainParams::mainnet()).is_none());
        assert!(genesis(&ChainParams::testnet()).is_none());
        let p = ChainParams::regtest();
        let g = genesis(&p).unwrap();
        assert_eq!(g, genesis(&p).unwrap(), "determinista");
        assert_eq!(g.header.prev_block, Hash48::ZERO);
        let target = target_from_bits(g.header.bits).unwrap();
        assert!(meets_target(&sha256d(&g.header.to_bytes()), target));
        assert_eq!(ids::tx_merkle_root(&g), g.header.merkle_root);
    }
}
