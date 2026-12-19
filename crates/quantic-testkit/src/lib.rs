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
use quantic_wallet::{AccountKeys, Wallet, WalletPath};

pub mod carga;
pub mod lote_l2;
pub mod peor_bloque;
pub mod red;

/// Frase fija de prueba (NO usar con fondos reales).
pub const TEST_MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

pub fn test_keys(index: u32) -> AccountKeys {
    let p = ChainParams::regtest();
    Wallet::from_mnemonic(TEST_MNEMONIC, "")
        .unwrap()
        .keys(
            &WalletPath::receive(p.bip44_coin_type, 0, index).unwrap(),
            p.recovery_params,
        )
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
        extensions: Vec::new(),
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

/// Lo que hace un pool de Bitcoin con el trabajo de `getauxblock`: pone `commitment` una vez en
/// el scriptSig de su coinbase, arma el árbol de Merkle con otra tx al lado y mina el
/// encabezado de 80 bytes hasta que SHA-256d ≤ `target` (el objetivo **de Quantic**, en
/// big-endian, tal como lo da el RPC). Devuelve la prueba lista para `submitauxblock`.
pub fn merge_mine(commitment: &[u8], target_be: [u8; 32]) -> quantic_primitives::AuxPow {
    use quantic_primitives::{AuxPow, Hash32};
    // Coinbase de Bitcoin (serialización sin testigo): versión, 1 entrada nula con el
    // compromiso en el scriptSig, 1 salida, lock_time.
    let mut cb = Vec::new();
    cb.extend_from_slice(&1u32.to_le_bytes());
    cb.push(1);
    cb.extend_from_slice(&[0; 32]);
    cb.extend_from_slice(&u32::MAX.to_le_bytes());
    let script: Vec<u8> = [&[0x03, 0x40, 0x0d, 0x03][..], commitment].concat();
    cb.push(u8::try_from(script.len()).unwrap());
    cb.extend_from_slice(&script);
    cb.extend_from_slice(&u32::MAX.to_le_bytes());
    cb.push(1);
    cb.extend_from_slice(&625_000_000u64.to_le_bytes());
    cb.push(0);
    cb.extend_from_slice(&0u32.to_le_bytes());
    // Árbol de 2 hojas: la coinbase (índice 0) y otra tx.
    let sibling = Hash32([0x42; 32]);
    let root = sha256d(&[sha256d(&cb).0, sibling.0].concat());
    let mut header = [0u8; 80];
    header[..4].copy_from_slice(&0x2000_0000u32.to_le_bytes());
    header[4..36].copy_from_slice(&[0x11; 32]);
    header[36..68].copy_from_slice(&root.0);
    header[68..72].copy_from_slice(&1_700_000_000u32.to_le_bytes());
    header[72..76].copy_from_slice(&0x1703_0ecdu32.to_le_bytes());
    let target = ruint::aliases::U256::from_be_bytes(target_be);
    let mut nonce = 0u32;
    loop {
        header[76..80].copy_from_slice(&nonce.to_le_bytes());
        if meets_target(&sha256d(&header), target) {
            break;
        }
        nonce = nonce
            .checked_add(1)
            .expect("sin nonce que alcance el objetivo");
    }
    AuxPow {
        parent_coinbase: cb,
        coinbase_branch: vec![sibling],
        parent_header: header,
    }
}
