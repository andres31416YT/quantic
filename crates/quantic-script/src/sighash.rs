//! Mensaje que firma cada entrada. Solo existe el modo "todo" (equivalente a SIGHASH_ALL):
//! la firma cubre todas las entradas, todos los montos gastados, todas las salidas y la hoja
//! usada. Menos modos = menos sorpresas (no hay SIGHASH_SINGLE ni ANYONECANPAY).
//!
//! Con `version ≥ 2` (L2-5) el mensaje va con su propia etiqueta, `QTC-SH-EXT-v1`, y cubre
//! además las extensiones (su codificación canónica, la misma del txid). Sin eso, un tercero
//! podría cambiarlas sin invalidar las firmas y cambiar el txid. La etiqueta distinta separa
//! los dominios: una firma de versión 1 nunca vale como de versión ≥ 2, ni al revés. Con
//! `version` 1 el mensaje es exactamente el de siempre.
use quantic_crypto::hash::{tagged, tags};
use quantic_primitives::{
    Encodable, Hash48, Transaction, TxOut, encode::write_varint, tx::EXTENSIONS_MIN_VERSION,
};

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
    let version = tx.version.to_le_bytes();
    let prevouts = tagged("Quantic/sh-prevouts", &[&prevouts]).0;
    let seqs = tagged("Quantic/sh-sequences", &[&seqs]).0;
    let spent_b = tagged("Quantic/sh-spent", &[&spent_b]).0;
    let outs = tagged("Quantic/sh-outputs", &[&outs]).0;
    let lock_time = tx.lock_time.to_le_bytes();
    let index = index.to_le_bytes();
    let common: [&[u8]; 8] = [
        &version,
        &prevouts,
        &seqs,
        &spent_b,
        &outs,
        &lock_time,
        &index,
        &leaf_hash.0,
    ];
    if tx.version < EXTENSIONS_MIN_VERSION {
        return tagged(tags::SIGHASH, &common);
    }
    // Versión ≥ 2: otro dominio, y las extensiones al final (n ‖ (kind ‖ len ‖ datos)*).
    let mut ext = Vec::new();
    write_varint(&mut ext, tx.extensions.len() as u64);
    for e in &tx.extensions {
        e.kind.encode(&mut ext);
        write_varint(&mut ext, e.data.len() as u64);
        ext.extend_from_slice(&e.data);
    }
    let mut parts: Vec<&[u8]> = common.to_vec();
    parts.push(&ext);
    tagged(tags::SIGHASH_EXT, &parts)
}
