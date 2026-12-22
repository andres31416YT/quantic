//! Verificación de una entrada.
//!
//! El primer elemento del testigo es siempre la hoja y el segundo, la prueba Merkle (la
//! concatenación de hashes hermanos de 48 bytes). La hoja se decodifica **antes** de exigir una
//! forma, porque la forma depende de la versión:
//!
//! - hoja A (0x01): exactamente `[hoja, prueba, σ_schnorr ‖ σ_mldsa]`;
//! - hoja B (0x02): exactamente `[hoja, prueba, σ_slh]`;
//! - hoja de política (0x03): exactamente `[hoja, prueba, preimagen_o_vacío, selector,
//!   firma_1 … firma_k]` (`4 + k` elementos);
//! - versión desconocida: cualquier número de elementos (el tope de 16 lo pone la
//!   decodificación del testigo); sin prueba, la prueba es vacía. Válida en consenso si la hoja
//!   está en el compromiso: así una versión nueva entra por soft fork, con el testigo que defina
//!   su QIP. La política la rechaza (`NonStandardLeaf`).
use quantic_crypto::{hybrid, mldsa, schnorr, slhdsa};
use quantic_primitives::{Hash48, Transaction, TxOut, tx::MAX_WITNESS_ITEMS};
use rayon::prelude::*;
use thiserror::Error;

use crate::{
    leaf::{Leaf, PolicyLeaf, policy_key_hash, root_from_path},
    sighash::sighash,
};

/// Umbral de `lock_time`: por debajo es altura, desde aquí es tiempo (igual que el consenso).
pub const LOCKTIME_THRESHOLD: u32 = 500_000_000;
/// `sequence` que desactiva el `lock_time` de la tx.
pub const SEQUENCE_FINAL: u32 = 0xFFFF_FFFF;
/// Bit 31 de `sequence`: sin bloqueo relativo.
pub const SEQUENCE_DISABLE_FLAG: u32 = 1 << 31;
/// Bit 22 de `sequence`: bloqueo relativo por tiempo (si no, por bloques).
pub const SEQUENCE_TYPE_FLAG: u32 = 1 << 22;
/// Bits 0–15 de `sequence`: valor del bloqueo relativo.
pub const SEQUENCE_MASK: u32 = 0xFFFF;

/// Largo de cada `firma_i` de la hoja de política: llave híbrida completa y firma híbrida.
pub const POLICY_SIG_ITEM_LEN: usize =
    schnorr::PK_LEN + mldsa::PK_LEN + schnorr::SIG_LEN + mldsa::SIG_LEN;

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
    /// Hoja de política: la preimagen no corresponde al hashlock.
    #[error("preimagen incorrecta")]
    BadPreimage,
    /// Hoja de política: la tx no cumple `after` u `older`.
    #[error("bloqueo de la hoja no cumplido")]
    LockNotMet,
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
    // Las hojas 0x01 y 0x02 exigen exactamente un elemento más: la firma. La 0x03 comprueba su
    // forma aparte, antes de calcular el compromiso.
    let sig_b: &[u8] = match (&leaf, extra) {
        (Leaf::Unknown { .. }, _) => &[],
        (Leaf::Policy(p), _) => {
            check_policy_shape(p, extra)?;
            &[]
        }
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
            // EXPERIMENTAL solo-schnorr: la firma es solo Schnorr (64 bytes).
            if sig_b.len() != schnorr::SIG_LEN {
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
        Leaf::Policy(p) => verify_policy(&p, tx, input.sequence, extra, &msg.0),
        // Consenso: válida (permite soft forks). Política: no se retransmite.
        Leaf::Unknown { .. } if flags.discourage_unknown_leaf => Err(ScriptError::NonStandardLeaf),
        Leaf::Unknown { .. } => Ok(()),
    }
}

/// Forma del testigo de la hoja de política, sin hashes ni firmas: `extra` =
/// `[preimagen_o_vacío, selector, firma_1 … firma_k]`.
fn check_policy_shape(p: &PolicyLeaf, extra: &[Vec<u8>]) -> Result<(), ScriptError> {
    let k = usize::from(p.k);
    let [pre, sel, sigs @ ..] = extra else {
        return Err(ScriptError::BadWitness);
    };
    if sigs.len() != k || sigs.iter().any(|s| s.len() != POLICY_SIG_ITEM_LEN) {
        return Err(ScriptError::BadWitness);
    }
    let want_pre = if p.hashlock.is_some() { 32 } else { 0 };
    if pre.len() != want_pre {
        return Err(ScriptError::BadWitness);
    }
    let sel = selector(sel).ok_or(ScriptError::BadWitness)?;
    let n = p.keys.len();
    if sel.count_ones() as usize != k || (n < 16 && sel >> n != 0) {
        return Err(ScriptError::BadWitness);
    }
    Ok(())
}

fn selector(b: &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(<[u8; 2]>::try_from(b).ok()?))
}

/// Hoja de política, tras la forma y el compromiso. Orden (barato primero): hashes de llave →
/// hashlock → bloqueos → firmas.
fn verify_policy(
    p: &PolicyLeaf,
    tx: &Transaction,
    sequence: u32,
    extra: &[Vec<u8>],
    msg: &[u8],
) -> Result<(), ScriptError> {
    let [pre, sel, sigs @ ..] = extra else {
        return Err(ScriptError::BadWitness);
    };
    let sel = selector(sel).ok_or(ScriptError::BadWitness)?;
    // Firmantes elegidos, en orden creciente de índice.
    let chosen = (0..p.keys.len()).filter(|i| sel & (1 << i) != 0);
    let mut parsed = Vec::with_capacity(sigs.len());
    for (i, item) in chosen.zip(sigs) {
        let (s_pk, r) = item.split_at(schnorr::PK_LEN);
        let (m_pk, r) = r.split_at(mldsa::PK_LEN);
        let (s_sig, m_sig) = r.split_at(schnorr::SIG_LEN);
        let pk = hybrid::PublicKey {
            schnorr: s_pk.try_into().map_err(|_| ScriptError::BadWitness)?,
            mldsa: m_pk.to_vec(),
        };
        if p.keys.get(i) != Some(&policy_key_hash(&pk)) {
            return Err(ScriptError::BadSignature);
        }
        let sig = hybrid::HybridSignature {
            schnorr: s_sig.try_into().map_err(|_| ScriptError::BadWitness)?,
            mldsa: m_sig.to_vec(),
        };
        parsed.push((pk, sig));
    }
    if parsed.len() != usize::from(p.k) {
        return Err(ScriptError::BadWitness);
    }
    if let Some((kind, h)) = &p.hashlock
        && kind.digest(pre) != *h
    {
        return Err(ScriptError::BadPreimage);
    }
    if let Some(after) = p.after
        && !after_ok(after, tx.lock_time, sequence)
    {
        return Err(ScriptError::LockNotMet);
    }
    if let Some(older) = p.older
        && !older_ok(older, sequence)
    {
        return Err(ScriptError::LockNotMet);
    }
    // En paralelo: una entrada 12-de-12 es una tarea 12 veces más larga que una 0x01, y en
    // serie dejaría hilos ociosos al final de un bloque (medido en `benches/peor_bloque.rs`).
    parsed
        .par_iter()
        .try_for_each(|(pk, sig)| hybrid::verify(pk, msg, sig))
        .map_err(|_| ScriptError::BadSignature)
}

/// `after`, como CLTV (BIP-65): `lock_time` del mismo tipo y ≥ `after`, y la entrada no
/// desactiva el `lock_time`. Que el `lock_time` ya haya llegado lo exige el consenso (C20).
pub fn after_ok(after: u32, lock_time: u32, sequence: u32) -> bool {
    sequence != SEQUENCE_FINAL
        && (after < LOCKTIME_THRESHOLD) == (lock_time < LOCKTIME_THRESHOLD)
        && lock_time >= after
}

/// `older`, como CSV (BIP-112): bit 31 a 0 en los dos, mismo tipo (bit 22) y valor de la
/// entrada ≥ `older`. Que el bloqueo relativo se cumpla lo exige el consenso (C21).
pub fn older_ok(older: u32, sequence: u32) -> bool {
    older & SEQUENCE_DISABLE_FLAG == 0
        && sequence & SEQUENCE_DISABLE_FLAG == 0
        && older & SEQUENCE_TYPE_FLAG == sequence & SEQUENCE_TYPE_FLAG
        && sequence & SEQUENCE_MASK >= older & SEQUENCE_MASK
}
