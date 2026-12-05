//! Mercado de tarifas: tarifa base por vbyte (estilo EIP-1559) que se **quema**, más una
//! propina libre para el minero. El testigo (firmas) pesa 1/4 en el vsize.
//!
//! `base' = base · (1 + (usado − objetivo) / objetivo / 8)`. El uso se mide en **bytes del
//! bloque**, la misma unidad que el límite adaptativo; la tarifa se sigue cobrando por vbyte.
//! El objetivo es [`base_fee_target`] (S9). Quemar la base impide que un minero llene bloques
//! gratis para subirla.

/// Tarifa base mínima, quanta por vbyte.
/// S10: mínimo de consenso. El mínimo en USD es política del mempool y se ajusta sin bifurcación.
pub const MIN_BASE_FEE: u64 = 1;

/// Objetivo de la tarifa base (S9): 4/5 del máximo (6,4 MB). Es la mediana con la que el
/// límite adaptativo llega a 8 MB (1,25 × 6,4 = 8), así la capacidad puede crecer con uso real.
/// Con objetivo = límite/2 el límite quedaba clavado en 4 MB y el uso en 2 MB.
pub fn base_fee_target(p: &crate::params::ChainParams) -> u64 {
    p.max_block_bytes / 5 * 4
}

/// Tarifa base del siguiente bloque. `used_bytes` y `target_bytes` son bytes del bloque.
/// Todavía no la llama la validación de bloques (issue #19).
pub fn next_base_fee(base: u64, used_bytes: u64, target_bytes: u64) -> u64 {
    if target_bytes == 0 {
        return base.max(MIN_BASE_FEE);
    }
    let b = base as i128;
    let delta = b * (used_bytes as i128 - target_bytes as i128) / target_bytes as i128 / 8;
    // Si la base es pequeña, sube al menos 1 cuando el bloque supera el objetivo.
    let delta = if used_bytes > target_bytes {
        delta.max(1)
    } else {
        delta
    };
    let next = (b + delta).clamp(MIN_BASE_FEE as i128, u64::MAX as i128);
    next as u64
}

/// Reparte la tarifa de una transacción: (quemado, propina). `None` si no cubre la base.
pub fn split_fee(fee: u64, vsize: u64, base_fee: u64) -> Option<(u64, u64)> {
    let burn = vsize.checked_mul(base_fee)?;
    let tip = fee.checked_sub(burn)?;
    Some((burn, tip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_sube_y_baja() {
        assert_eq!(next_base_fee(800, 2_000_000, 2_000_000), 800);
        assert_eq!(next_base_fee(800, 4_000_000, 2_000_000), 900);
        assert_eq!(next_base_fee(800, 0, 2_000_000), 700);
        assert_eq!(next_base_fee(1, 0, 2_000_000), MIN_BASE_FEE);
    }

    #[test]
    fn objetivo_mainnet() {
        use crate::params::ChainParams;
        assert_eq!(base_fee_target(&ChainParams::mainnet()), 6_400_000);
        // Con esa mediana el límite adaptativo llega justo al máximo: 1,25 × 6,4 MB = 8 MB.
        let p = ChainParams::mainnet();
        assert_eq!(base_fee_target(&p) / 4 * 5, p.max_block_bytes);
    }
}
