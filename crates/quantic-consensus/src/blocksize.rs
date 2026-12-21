//! Límite de bloque adaptativo (4–8 MB) con penalización cuadrática al estilo Monero.
//!
//! * `m` = mediana de los tamaños de los últimos 720 bloques (24 h).
//! * Límite duro `L = clamp(1,25·m, 4 MB, 8 MB)`.
//! * Zona libre `P = clamp(m, 4 MB, 8 MB)`. Un bloque de tamaño `s` con `P < s ≤ L`
//!   pierde `subsidio · ((s − P)/P)²` (esa parte se quema). Llenar bloques con spam cuesta
//!   recompensa, así el límite solo crece con demanda real.
//!
//! **Costo por firma (C23).** El límite duro y la penalización miden el **costo** del bloque: sus
//! bytes, salvo que una tx verifique más firmas ML-DSA-87 de las que caben en sus bytes. Cada tx
//! cuenta `max(bytes, firmas × MLDSA_SIG_COST)`. `MLDSA_SIG_COST` es lo que ocupa la entrada 0x01
//! más chica posible, así que una tx de hojas 0x01 y 0x02 cuesta siempre sus bytes, y ninguna
//! hoja mete más firmas por bloque que la 0x01. La mediana (C8) y la tarifa base (C10) siguen en
//! bytes.
use quantic_primitives::{Block, Encodable, Transaction};
use quantic_script::leaf::mldsa_sig_count;

use crate::params::ChainParams;

/// Bytes de la entrada 0x01 más chica posible (hoja sola, prueba vacía): `prevout` (52) +
/// `sequence` (4) + número de elementos (1) + hoja (3 + 2 625) + prueba (1) + firma (3 + 4 691).
pub const MLDSA_SIG_COST: u64 = 52 + 4 + 1 + (3 + 2_625) + 1 + (3 + 4_691);

/// Costo de una tx con `bytes` bytes y `sigs` firmas ML-DSA-87.
pub fn cost(bytes: u64, sigs: u64) -> u64 {
    bytes.max(sigs.saturating_mul(MLDSA_SIG_COST))
}

/// Costo de una tx: `max(bytes, firmas ML-DSA-87 × MLDSA_SIG_COST)`.
pub fn tx_cost(tx: &Transaction) -> u64 {
    cost(tx.to_bytes().len() as u64, tx_sigs(tx))
}

/// Firmas ML-DSA-87 que verifica una tx (suma de [`mldsa_sig_count`] de sus entradas).
pub fn tx_sigs(tx: &Transaction) -> u64 {
    tx.inputs
        .iter()
        .map(|i| mldsa_sig_count(i.witness.0.first().map(Vec::as_slice)))
        .sum()
}

fn tx_sig_floor(tx: &Transaction) -> u64 {
    tx_sigs(tx).saturating_mul(MLDSA_SIG_COST)
}

/// Tamaño del bloque para el consenso (C8, C10, C23): sus bytes **sin la AuxPoW** (queda el byte
/// que dice que no hay). La AuxPoW no entra en el id del bloque, así que dos nodos pueden tener
/// dos distintas para el mismo bloque; si contara, calcularían reglas distintas para el siguiente.
pub fn block_bytes(b: &Block) -> u64 {
    let aux = b.aux_pow.as_ref().map_or(0, |a| a.to_bytes().len());
    b.to_bytes().len().saturating_sub(aux) as u64
}

/// Costo de un bloque: sus bytes más lo que cada tx paga por encima de sus bytes por firmas.
/// Igual a los bytes si ninguna tx pasa el mínimo por firma.
pub fn block_cost(b: &Block) -> u64 {
    block_cost_with_len(b, block_bytes(b))
}

/// [`block_cost`] con los bytes del bloque ([`block_bytes`]) ya calculados.
pub fn block_cost_with_len(b: &Block, bytes: u64) -> u64 {
    b.txs.iter().fold(bytes, |acc, tx| {
        let floor = tx_sig_floor(tx);
        if floor == 0 {
            return acc;
        }
        let tb = tx.to_bytes().len() as u64;
        acc.saturating_add(floor.saturating_sub(tb))
    })
}

fn median(v: &[u64]) -> u64 {
    if v.is_empty() {
        return 0;
    }
    let mut s = v.to_vec();
    s.sort_unstable();
    s.get(s.len() / 2).copied().unwrap_or(0)
}

/// Límite duro y zona libre para el siguiente bloque.
/// `recent` = tamaños de hasta `block_median_window` bloques anteriores.
pub fn limits(recent: &[u64], p: &ChainParams) -> (u64, u64) {
    let w = recent.len().saturating_sub(p.block_median_window);
    let m = median(recent.get(w..).unwrap_or(&[]));
    let hard = (m.saturating_mul(5) / 4).clamp(p.min_block_bytes, p.max_block_bytes);
    let free = m.clamp(p.min_block_bytes, p.max_block_bytes);
    (hard, free)
}

/// Subsidio tras la penalización. `None` si el bloque supera el límite duro.
pub fn penalized_subsidy(subsidy: u64, size: u64, hard: u64, free: u64) -> Option<u64> {
    if size > hard {
        return None;
    }
    if size <= free || free == 0 {
        return Some(subsidy);
    }
    let excess = (size - free) as u128;
    let f = free as u128;
    let penalty = (subsidy as u128) * excess * excess / (f * f);
    Some(subsidy.saturating_sub(penalty.min(subsidy as u128) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limites_en_rango() {
        let p = ChainParams::mainnet();
        assert_eq!(limits(&[100_000; 720], &p), (4_000_000, 4_000_000));
        assert_eq!(limits(&[6_000_000; 720], &p), (7_500_000, 6_000_000));
        assert_eq!(limits(&[20_000_000; 720], &p), (8_000_000, 8_000_000));
    }

    #[test]
    fn penalizacion_cuadratica() {
        assert_eq!(
            penalized_subsidy(1000, 4_000_000, 5_000_000, 4_000_000),
            Some(1000)
        );
        // 25 % por encima de la zona libre -> pierde 6,25 %
        assert_eq!(
            penalized_subsidy(1000, 5_000_000, 5_000_000, 4_000_000),
            Some(938)
        );
        assert_eq!(
            penalized_subsidy(1000, 5_000_001, 5_000_000, 4_000_000),
            None
        );
    }
}
