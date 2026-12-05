//! Identificadores de transacciones y bloques.
use quantic_primitives::{Block, BlockHeader, Encodable, Hash48, Transaction};

use crate::hash::{merkle_root, tagged, tags};

/// txid = SHA3-384 etiquetado de la transacción sin testigos.
pub fn txid(tx: &Transaction) -> Hash48 {
    tagged(tags::TXID, &[&tx.base_bytes()])
}

/// wtxid = SHA3-384 etiquetado de la transacción completa.
pub fn wtxid(tx: &Transaction) -> Hash48 {
    tagged(tags::WTXID, &[&tx.to_bytes()])
}

/// Id de bloque = SHA3-384 etiquetado del encabezado (sin AuxPoW).
pub fn block_id(h: &BlockHeader) -> Hash48 {
    tagged(tags::BLOCK, &[&h.to_bytes()])
}

/// Raíz Merkle de txid.
pub fn tx_merkle_root(b: &Block) -> Hash48 {
    merkle_root(&b.txs.iter().map(txid).collect::<Vec<_>>())
}

/// Raíz Merkle de wtxid (el de la coinbase se fija en cero, como en BIP-141).
pub fn witness_merkle_root(b: &Block) -> Hash48 {
    let ids: Vec<Hash48> = b
        .txs
        .iter()
        .enumerate()
        .map(|(i, t)| if i == 0 { Hash48::ZERO } else { wtxid(t) })
        .collect();
    merkle_root(&ids)
}
