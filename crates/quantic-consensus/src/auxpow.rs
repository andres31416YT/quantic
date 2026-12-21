//! Minería fusionada con Bitcoin (AuxPoW).
//!
//! Un pool de Bitcoin incluye en su coinbase `"QNTCBLK:" ‖ id_bloque_quantic (48 B)`.
//! Si el encabezado de Bitcoin cumple el objetivo **de Quantic**, ese trabajo vale para el
//! bloque de Quantic, aunque no alcance el objetivo de Bitcoin. El minero no gasta energía
//! extra; el atacante necesita una fracción del hashrate de Bitcoin.
//!
//! Comprobaciones (todas obligatorias):
//! 0. La coinbase mide como mucho [`MAX_PARENT_COINBASE`] y la rama tiene como mucho
//!    [`MAX_COINBASE_BRANCH`] niveles. La AuxPoW no cuenta en el tamaño del bloque (C8): estos son
//!    sus únicos topes.
//! 1. La coinbase contiene la etiqueta exactamente **una** vez, seguida del id esperado.
//! 2. La rama Merkle lleva el txid de la coinbase a la raíz del encabezado de Bitcoin.
//! 3. SHA-256d(encabezado de Bitcoin) ≤ objetivo de Quantic.
use quantic_crypto::hash::sha256d;
use quantic_primitives::{
    AuxPow, Hash32, Hash48,
    block::{MAX_COINBASE_BRANCH, MAX_PARENT_COINBASE},
};
use ruint::aliases::U256;
use thiserror::Error;

use crate::pow::meets_target;

/// Errores de AuxPoW.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuxPowError {
    /// Coinbase o rama por encima de su tope.
    #[error("auxpow demasiado grande")]
    TooLarge,
    /// Etiqueta ausente, repetida o con otro id.
    #[error("compromiso del bloque ausente o ambiguo en la coinbase")]
    BadCommitment,
    /// La coinbase no está en el bloque de Bitcoin.
    #[error("rama Merkle de la coinbase inválida")]
    BadBranch,
    /// Trabajo insuficiente.
    #[error("trabajo insuficiente")]
    InsufficientWork,
}

fn count_occurrences(hay: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return Vec::new();
    }
    (0..=hay.len() - needle.len())
        .filter(|&i| hay.get(i..i + needle.len()) == Some(needle))
        .collect()
}

/// Valida la prueba auxiliar para el bloque `block_id` con objetivo `target`.
pub fn check_auxpow(
    aux: &AuxPow,
    block_id: &Hash48,
    tag: &[u8],
    target: U256,
) -> Result<(), AuxPowError> {
    // 0. Topes propios, antes de recorrer nada.
    if aux.parent_coinbase.len() as u64 > MAX_PARENT_COINBASE
        || aux.coinbase_branch.len() as u64 > MAX_COINBASE_BRANCH
    {
        return Err(AuxPowError::TooLarge);
    }
    // 1. Compromiso único.
    let pos = count_occurrences(&aux.parent_coinbase, tag);
    let [p] = pos.as_slice() else {
        return Err(AuxPowError::BadCommitment);
    };
    let start = p + tag.len();
    let committed = aux
        .parent_coinbase
        .get(start..start + 48)
        .ok_or(AuxPowError::BadCommitment)?;
    if committed != block_id.0 {
        return Err(AuxPowError::BadCommitment);
    }
    // 2. Coinbase dentro del bloque padre (índice 0: siempre es el hijo izquierdo).
    let mut h: Hash32 = sha256d(&aux.parent_coinbase);
    for sib in &aux.coinbase_branch {
        h = sha256d(&[h.0, sib.0].concat());
    }
    let root = aux
        .parent_header
        .get(36..68)
        .ok_or(AuxPowError::BadBranch)?;
    if h.0 != root {
        return Err(AuxPowError::BadBranch);
    }
    // 3. Trabajo.
    if !meets_target(&sha256d(&aux.parent_header), target) {
        return Err(AuxPowError::InsufficientWork);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rechaza_compromiso_duplicado() {
        let id = Hash48([7u8; 48]);
        let mut cb = b"QNTCBLK:".to_vec();
        cb.extend_from_slice(&id.0);
        cb.extend_from_slice(b"QNTCBLK:");
        cb.extend_from_slice(&id.0);
        let aux = AuxPow {
            parent_coinbase: cb,
            coinbase_branch: vec![],
            parent_header: [0u8; 80],
        };
        assert_eq!(
            check_auxpow(&aux, &id, b"QNTCBLK:", U256::MAX),
            Err(AuxPowError::BadCommitment)
        );
    }

    #[test]
    fn acepta_prueba_valida() {
        let id = Hash48([7u8; 48]);
        let mut cb = b"coinbase-btc QNTCBLK:".to_vec();
        cb.extend_from_slice(&id.0);
        let mut header = [0u8; 80];
        header[36..68].copy_from_slice(&sha256d(&cb).0); // coinbase sola en el bloque
        let aux = AuxPow {
            parent_coinbase: cb,
            coinbase_branch: vec![],
            parent_header: header,
        };
        assert!(check_auxpow(&aux, &id, b"QNTCBLK:", U256::MAX).is_ok());
        assert_eq!(
            check_auxpow(&aux, &id, b"QNTCBLK:", U256::ZERO),
            Err(AuxPowError::InsufficientWork)
        );
    }
}
