//! Utilidades para pruebas de integración en regtest.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use quantic_consensus::{
    ChainParams,
    pow::{meets_target, target_from_bits},
};
use quantic_crypto::{hash::sha256d, ids};
use quantic_primitives::{
    Amount, Block, BlockHeader, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_wallet::{AccountKeys, Wallet};

/// Frase fija de prueba (NO usar con fondos reales).
pub const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

pub fn test_keys(index: u32) -> AccountKeys {
    Wallet::from_mnemonic(TEST_MNEMONIC, "")
        .unwrap()
        .keys(0, index, ChainParams::regtest().recovery_params)
        .unwrap()
}

pub fn coinbase(height: u64, value: u64, to: Hash48) -> Transaction {
    Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint::NULL,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut {
            value: Amount(value),
            commitment: to,
            reveal: None,
        }],
        lock_time: height as u32,
    }
}

/// Arma y mina (regtest, dificultad mínima) un bloque.
pub fn mine(params: &ChainParams, prev: Hash48, time: u64, txs: Vec<Transaction>) -> Block {
    let mut b = Block {
        header: BlockHeader {
            version: 1,
            prev_block: prev,
            merkle_root: Hash48::ZERO,
            witness_root: Hash48::ZERO,
            time,
            bits: params.pow_limit_bits,
            nonce: 0,
        },
        aux_pow: None,
        txs,
    };
    b.header.merkle_root = ids::tx_merkle_root(&b);
    b.header.witness_root = ids::witness_merkle_root(&b);
    let target = target_from_bits(b.header.bits).unwrap();
    while !meets_target(&sha256d(&b.header.to_bytes()), target) {
        b.header.nonce += 1;
    }
    b
}
