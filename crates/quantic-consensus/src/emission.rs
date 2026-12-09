//! Emisión: reducción a la mitad cada 4 años y emisión de cola permanente para pagar
//! seguridad cuando las tarifas son bajas.
//!
//! S1 fijado: ~12,22 M QTIC al llegar a la cola (año 20, 5.ª reducción), luego +78.840 QTIC/año
//! (0,65 % y bajando). Sin preminado.
use quantic_primitives::Amount;

/// Subsidio inicial: 6 QTIC (S1).
pub const INITIAL_SUBSIDY: u64 = 6 * Amount::COIN;
/// Bloques entre reducciones: 4 años a 120 s.
pub const HALVING_INTERVAL: u64 = 1_051_200;
/// Emisión de cola por bloque: 0,3 QTIC (S1).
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

    /// La 4.ª reducción (0,375 QTIC) todavía supera la cola; la 5.ª (0,1875) ya no.
    #[test]
    fn cola_desde_quinta_reduccion() {
        assert_eq!(subsidy(HALVING_INTERVAL * 4), INITIAL_SUBSIDY >> 4);
        assert_eq!(subsidy(HALVING_INTERVAL * 5), TAIL_SUBSIDY);
    }
}
