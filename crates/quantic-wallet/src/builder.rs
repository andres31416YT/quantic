//! Construcción y firma de transacciones.
use quantic_crypto::CryptoError;
use quantic_primitives::{Hash48, Transaction, TxOut, Witness};
use quantic_script::{leaf::standard_commitment, sighash::sighash};

use crate::keys::AccountKeys;

/// Compromiso estándar (hoja A + hoja B) de unas llaves.
pub fn commitment(k: &AccountKeys) -> Hash48 {
    standard_commitment(&k.leaf_a(), &k.leaf_b()).0
}

/// Firma la entrada `index` con la hoja A. `spent` = salidas gastadas por todas las entradas.
pub fn sign_input(
    tx: &mut Transaction,
    index: usize,
    spent: &[TxOut],
    k: &AccountKeys,
) -> Result<(), CryptoError> {
    let (_, path_a, _) = standard_commitment(&k.leaf_a(), &k.leaf_b());
    let leaf = k.leaf_a();
    let idx = u32::try_from(index).map_err(|_| CryptoError::InvalidSignature)?;
    let msg = sighash(tx, idx, spent, &leaf.hash());
    let sig = k.hybrid.sign(&msg.0)?;
    let path: Vec<u8> = path_a.iter().flat_map(|h| h.0).collect();
    let input = tx
        .inputs
        .get_mut(index)
        .ok_or(CryptoError::InvalidSignature)?;
    input.witness = Witness(vec![
        leaf.encode(),
        path,
        [&sig.schnorr[..], &sig.mldsa].concat(),
    ]);
    Ok(())
}
