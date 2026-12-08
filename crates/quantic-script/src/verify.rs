//! Verificación de una entrada.
//!
//! El primer elemento del testigo es siempre la hoja y el segundo, la prueba Merkle (la
//! concatenación de hashes hermanos de 48 bytes). La hoja se decodifica **antes** de exigir una
//! forma, porque la forma depende de la versión:
//!
//! - hoja A (0x01): exactamente `[hoja, prueba, σ_schnorr ‖ σ_mldsa]`;
//! - hoja B (0x02): exactamente `[hoja, prueba, σ_slh]`;
//! - versión desconocida: cualquier número de elementos (el tope de 16 lo pone la
//!   decodificación del testigo); sin prueba, la prueba es vacía. Válida en consenso si la hoja
//!   está en el compromiso: así una versión nueva entra por soft fork, con el testigo que defina
//!   su QIP. La política la rechaza (`NonStandardLeaf`).
use quantic_crypto::{hybrid, mldsa, schnorr, slhdsa};
use quantic_primitives::{Hash48, Transaction, TxOut, tx::MAX_WITNESS_ITEMS};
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
    let items = input.witness.0.as_slice();
    // La decodificación ya lo impide; se repite por si el testigo se armó en memoria.
    if items.len() as u64 > MAX_WITNESS_ITEMS {
        return Err(ScriptError::BadWitness);
    }
    let (leaf_b, rest) = items.split_first().ok_or(ScriptError::BadWitness)?;
    let leaf = Leaf::decode(leaf_b).ok_or(ScriptError::BadWitness)?;
    let (path_b, extra): (&[u8], &[Vec<u8>]) = match rest.split_first() {
        Some((p, e)) => (p, e),
        None => (&[], &[]),
    };
    // Las hojas conocidas exigen exactamente un elemento más: la firma.
    let sig_b: &[u8] = match (&leaf, extra) {
        (Leaf::Unknown { .. }, _) => &[],
        (_, [sig]) => sig,
        _ => return Err(ScriptError::BadWitness),
    };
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
