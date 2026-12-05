//! Límite de bloque adaptativo (4–8 MB) con penalización cuadrática al estilo Monero.
//!
//! * `m` = mediana de los tamaños de los últimos 720 bloques (24 h).
//! * Límite duro `L = clamp(1,25·m, 4 MB, 8 MB)`.
//! * Zona libre `P = clamp(m, 4 MB, 8 MB)`. Un bloque de tamaño `s` con `P < s ≤ L`
//!   pierde `subsidio · ((s − P)/P)²` (esa parte se quema). Llenar bloques con spam cuesta
//!   recompensa, así el límite solo crece con demanda real.
use crate::params::ChainParams;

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
