//! Emisión. SUPUESTO S1: los montos son de ejemplo; la forma (reducción cada 4 años y
//! emisión de cola permanente para pagar seguridad cuando las tarifas son bajas) es la decidida.
use quantic_primitives::Amount;

/// Subsidio inicial (SUPUESTO S1).
pub const INITIAL_SUBSIDY: u64 = 6 * Amount::COIN;
/// Bloques entre reducciones: 4 años a 120 s.
pub const HALVING_INTERVAL: u64 = 1_051_200;
/// Emisión de cola por bloque (SUPUESTO S1).
pub const TAIL_SUBSIDY: u64 = 3 * Amount::COIN / 10;

/// Subsidio del bloque a la altura `h`.
pub fn subsidy(h: u64) -> u64 {
    let halvings = h / HALVING_INTERVAL;
    let s = if halvings >= 64 {
        0
    } else {
        INITIAL_SUBSIDY >> halvings
    };
    s.max(TAIL_SUBSIDY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llega_a_la_cola() {
        assert_eq!(subsidy(0), INITIAL_SUBSIDY);
        assert_eq!(subsidy(HALVING_INTERVAL), INITIAL_SUBSIDY / 2);
        assert_eq!(subsidy(HALVING_INTERVAL * 30), TAIL_SUBSIDY);
    }
}
