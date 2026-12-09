//! Confirmaciones según monto (evaluación v2: 7 por defecto; con 30 % del hashrate el
//! éxito de un doble gasto es 0,067 % con las defensas activas).
//! Los umbrales están en quanta y son configurables por el comerciante.

/// Umbrales (quanta) que separan pagos chicos, medianos y grandes.
#[derive(Clone, Copy, Debug)]
pub struct ConfirmationPolicy {
    /// Hasta este monto: `small_confs`.
    pub medium_from: u64,
    /// Desde este monto: `large_confs`.
    pub large_from: u64,
}

impl Default for ConfirmationPolicy {
    fn default() -> Self {
        // S13: valores por defecto (100 QTIC y 10 000 QTIC); el comerciante puede subirlos,
        // nunca bajar de 7 confirmaciones.
        Self {
            medium_from: 100 * 100_000_000,
            large_from: 10_000 * 100_000_000,
        }
    }
}

impl ConfirmationPolicy {
    /// Confirmaciones exigidas para considerar firme un pago de `amount`.
    /// Nunca baja de 7, aunque el estudio de defensas consideraba 6 para montos chicos.
    pub fn required(&self, amount: u64) -> u32 {
        if amount >= self.large_from {
            21
        } else if amount >= self.medium_from {
            12
        } else {
            7
        }
    }
}
