//! Mensaje que firma cada entrada. Solo existe el modo "todo" (equivalente a SIGHASH_ALL):
//! la firma cubre todas las entradas, todos los montos gastados, todas las salidas y la hoja
//! usada. Menos modos = menos sorpresas (no hay SIGHASH_SINGLE ni ANYONECANPAY).
use quantic_crypto::hash::{tagged, tags};
use quantic_primitives::{Encodable, Hash48, Transaction, TxOut};

/// Calcula el sighash de la entrada `index`.
/// `spent` son las salidas que gastan las entradas, en el mismo orden.
pub fn sighash(tx: &Transaction, index: u32, spent: &[TxOut], leaf_hash: &Hash48) -> Hash48 {
    let mut prevouts = Vec::new();
    let mut seqs = Vec::new();
    for i in &tx.inputs {
        i.prevout.encode(&mut prevouts);
        i.sequence.encode(&mut seqs);
    }
    let mut spent_b = Vec::new();
    for o in spent {
        o.encode(&mut spent_b);
    }
    let mut outs = Vec::new();
    tx.outputs.encode(&mut outs);
    tagged(
        tags::SIGHASH,
        &[
            &tx.version.to_le_bytes(),
            &tagged("Quantic/sh-prevouts", &[&prevouts]).0,
            &tagged("Quantic/sh-sequences", &[&seqs]).0,
            &tagged("Quantic/sh-spent", &[&spent_b]).0,
            &tagged("Quantic/sh-outputs", &[&outs]).0,
            &tx.lock_time.to_le_bytes(),
            &index.to_le_bytes(),
            &leaf_hash.0,
        ],
    )
}
