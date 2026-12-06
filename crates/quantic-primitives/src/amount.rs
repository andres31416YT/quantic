//! Montos en la unidad mínima ("quanta"). 1 QTIC = 100 000 000 quanta.
use serde::{Deserialize, Serialize};

/// Monto no negativo con aritmética comprobada. Nunca hay desbordamiento silencioso.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Amount(pub u64);

impl Amount {
    /// Cero quanta.
    pub const ZERO: Amount = Amount(0);
    /// Quanta por QTIC.
    pub const COIN: u64 = 100_000_000;
    /// Tope duro por salida y por suma de salidas (regla de consenso).
    /// S1: tope por salida y por transacción, no suministro total. El suministro llega a 30 M
    /// hacia el año 245.
    pub const MAX_MONEY: Amount = Amount(30_000_000 * Self::COIN);

    /// Suma comprobada; `None` si desborda o supera `MAX_MONEY`.
    pub fn checked_add(self, o: Amount) -> Option<Amount> {
        self.0
            .checked_add(o.0)
            .map(Amount)
            .filter(|a| *a <= Self::MAX_MONEY)
    }
    /// Resta comprobada.
    pub fn checked_sub(self, o: Amount) -> Option<Amount> {
        self.0.checked_sub(o.0).map(Amount)
    }
    /// Verdadero si está dentro del rango de consenso.
    pub fn is_valid(self) -> bool {
        self <= Self::MAX_MONEY
    }
}
