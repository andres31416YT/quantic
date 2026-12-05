//! Disponibilidad por ventanas con decaimiento exponencial (como el sembrador de Bitcoin).

/// Ventanas: 2 h, 8 h, 1 día, 1 semana, 1 mes (segundos).
pub const WINDOWS: [u64; 5] = [7_200, 28_800, 86_400, 604_800, 2_592_000];

/// Umbrales de "nodo bueno" por ventana: (fiabilidad mínima, sondeos ponderados mínimos).
pub const THRESHOLDS: [(f64, f64); 5] = [
    (0.85, 2.0),
    (0.70, 4.0),
    (0.55, 8.0),
    (0.45, 16.0),
    (0.35, 32.0),
];

/// Una ventana.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Window {
    /// Peso acumulado (decae).
    pub weight: f64,
    /// Sondeos ponderados.
    pub count: f64,
    /// Éxitos ponderados.
    pub good: f64,
}

impl Window {
    /// Registra un sondeo hecho `age` segundos después del anterior.
    pub fn update(&mut self, ok: bool, age: u64, tau: u64) {
        let f = (-(age as f64) / tau as f64).exp();
        self.good = self.good * f + if ok { 1.0 - f } else { 0.0 };
        self.count = self.count * f + 1.0;
        self.weight = self.weight * f + (1.0 - f);
    }

    /// Fracción de sondeos exitosos en la ventana (0 sin datos).
    pub fn reliability(&self) -> f64 {
        if self.weight > 0.0 {
            self.good / self.weight
        } else {
            0.0
        }
    }
}

/// Disponibilidad de un nodo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Availability {
    /// Una por ventana de [`WINDOWS`].
    pub windows: [Window; 5],
}

impl Availability {
    /// Registra un sondeo.
    pub fn update(&mut self, ok: bool, age: u64) {
        for (w, tau) in self.windows.iter_mut().zip(WINDOWS) {
            w.update(ok, age, tau);
        }
    }

    /// ¿Supera el umbral de alguna ventana?
    pub fn reliable(&self) -> bool {
        self.windows
            .iter()
            .zip(THRESHOLDS)
            .any(|(w, (rel, count))| w.reliability() > rel && w.count > count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn siempre_arriba_es_fiable_y_siempre_caido_no() {
        let mut up = Availability::default();
        let mut down = Availability::default();
        for _ in 0..10 {
            up.update(true, 1_200);
            down.update(false, 1_200);
        }
        assert!(up.reliable());
        assert!(!down.reliable());
        assert!(up.windows[0].reliability() > 0.99);
        assert_eq!(down.windows[4].reliability(), 0.0);
    }

    #[test]
    fn la_ventana_corta_olvida_rapido() {
        let mut a = Availability::default();
        for _ in 0..50 {
            a.update(true, 1_200);
        }
        for _ in 0..6 {
            a.update(false, 1_200);
        }
        // Dos horas caído: la ventana de 2 h lo nota mucho más que la de un mes.
        assert!(a.windows[0].reliability() < 0.5);
        assert!(a.windows[4].reliability() > 0.85);
    }
}
