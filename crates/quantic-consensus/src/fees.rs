//! Mercado de tarifas: tarifa base por vbyte (estilo EIP-1559) que se **quema**, más una
//! propina libre para el minero. El testigo (firmas) pesa 1/4 en el vsize.
//!
//! `base' = base · (1 + (usado − objetivo) / objetivo / 8)`, con objetivo = límite/2
//! (SUPUESTO S9: une el objetivo de 4 MB del estudio de tarifas con el límite adaptativo).
//! Quemar la base impide que un minero llene bloques gratis para subirla.

/// Tarifa base mínima, quanta por vbyte (SUPUESTO S10: equivale a ~0,001 USD por tx típica).
pub const MIN_BASE_FEE: u64 = 1;

/// Tarifa base del siguiente bloque.
pub fn next_base_fee(base: u64, used_vbytes: u64, target_vbytes: u64) -> u64 {
    if target_vbytes == 0 {
        return base.max(MIN_BASE_FEE);
    }
    let b = base as i128;
    let delta = b * (used_vbytes as i128 - target_vbytes as i128) / target_vbytes as i128 / 8;
    // Si la base es pequeña, sube al menos 1 cuando el bloque supera el objetivo.
    let delta = if used_vbytes > target_vbytes {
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
}
