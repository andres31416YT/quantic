//! Verificación de una entrada.
//!
//! Testigo de la hoja A: `[hoja, prueba, σ_schnorr ‖ σ_mldsa]`.
//! Testigo de la hoja B: `[hoja, prueba, σ_slh]`.
//! `prueba` es la concatenación de hashes hermanos de 48 bytes.
use quantic_crypto::{hybrid, mldsa, schnorr, slhdsa};
use quantic_primitives::{Hash48, Transaction, TxOut};
use thiserror::Error;

use crate::{
    leaf::{Leaf, root_from_path},
    sighash::sighash,
};

/// Contexto FIPS 205 de las firmas de recuperación.
pub const RECOVERY_CTX: &[u8] = b"QTC-REC-v1";

/// Banderas que dependen del estado de la cadena o de la política del nodo.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScriptFlags {
    /// La válvula de emergencia está activa: la hoja B se puede gastar.
    pub recovery_active: bool,
    /// Política (no consenso): rechazar versiones de hoja desconocidas.
    pub discourage_unknown_leaf: bool,
}

/// Errores de script.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScriptError {
    /// Testigo con forma incorrecta.
    #[error("testigo mal formado")]
    BadWitness,
    /// La hoja no pertenece al compromiso de la salida.
    #[error("la hoja no coincide con el compromiso")]
    CommitmentMismatch,
    /// Firma inválida.
    #[error("firma inválida")]
    BadSignature,
    /// Hoja de recuperación sin válvula activa.
    #[error("hoja de recuperación no habilitada")]
    RecoveryNotActive,
    /// Versión de hoja desconocida rechazada por política.
    #[error("versión de hoja no estándar")]
    NonStandardLeaf,
}

fn parse_path(b: &[u8]) -> Option<Vec<Hash48>> {
    if !b.len().is_multiple_of(48) {
        return None;
    }
    b.chunks(48).map(Hash48::from_slice).collect()
}

/// Verifica la entrada `index` de `tx` contra las salidas gastadas `spent`.
pub fn verify_input(
    tx: &Transaction,
    index: usize,
    spent: &[TxOut],
    flags: ScriptFlags,
) -> Result<(), ScriptError> {
    let input = tx.inputs.get(index).ok_or(ScriptError::BadWitness)?;
    let prev = spent.get(index).ok_or(ScriptError::BadWitness)?;
    let [leaf_b, path_b, sig_b] = input.witness.0.as_slice() else {
        return Err(ScriptError::BadWitness);
    };
    let leaf = Leaf::decode(leaf_b).ok_or(ScriptError::BadWitness)?;
    let path = parse_path(path_b).ok_or(ScriptError::BadWitness)?;
    let lh = leaf.hash();
    if root_from_path(&lh, &path) != Some(prev.commitment) {
        return Err(ScriptError::CommitmentMismatch);
    }
    let idx = u32::try_from(index).map_err(|_| ScriptError::BadWitness)?;
    let msg = sighash(tx, idx, spent, &lh);

    match leaf {
        Leaf::Hybrid(pk) => {
            if sig_b.len() != schnorr::SIG_LEN + mldsa::SIG_LEN {
                return Err(ScriptError::BadWitness);
            }
            let (s, m) = sig_b.split_at(schnorr::SIG_LEN);
            let sig = hybrid::HybridSignature {
                schnorr: s.try_into().map_err(|_| ScriptError::BadWitness)?,
                mldsa: m.to_vec(),
            };
            hybrid::verify(&pk, &msg.0, &sig).map_err(|_| ScriptError::BadSignature)
        }
        Leaf::Recovery { params, pk } => {
            if !flags.recovery_active {
                return Err(ScriptError::RecoveryNotActive);
            }
            slhdsa::verify(params, &pk, &msg.0, RECOVERY_CTX, sig_b)
                .map_err(|_| ScriptError::BadSignature)
        }
        // Consenso: válida (permite soft forks). Política: no se retransmite.
        Leaf::Unknown { .. } if flags.discourage_unknown_leaf => Err(ScriptError::NonStandardLeaf),
        Leaf::Unknown { .. } => Ok(()),
    }
}
