//! Elección de cadena con tres defensas medidas en la simulación (`simulacion-red/defensas.py`):
//!
//! 1. **Límite de reorganización**: nunca se deshacen más de 20 bloques de forma automática.
//! 2. **Penalización por bloques ocultos**: una rama que apareció tarde (minada en secreto)
//!    necesita el **doble** de trabajo que la rama visible. Con 30 % del hashrate y 6
//!    confirmaciones, el éxito del atacante baja de 15,6 % a 0,15 %.
//! 3. **Modo seguro**: si una rama válida con más trabajo diverge más de 20 bloques, el nodo
//!    no la sigue ni la ignora en silencio: deja de confirmar pagos y alerta al operador
//!    hasta el siguiente checkpoint.
use ruint::aliases::U256;

/// Segundos de gracia antes de considerar "oculta" una rama (un intervalo de bloque).
pub const WITHHOLD_GRACE_SECS: u64 = 120;

/// Resumen de una rama desde el ancestro común.
#[derive(Clone, Copy, Debug)]
pub struct Branch {
    /// Trabajo acumulado desde el ancestro común.
    pub work: U256,
    /// Bloques desde el ancestro común.
    pub depth: u64,
    /// Momento (local) en que vimos el primer bloque de la rama tras el ancestro.
    pub first_seen: u64,
}

/// Decisión.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForkDecision {
    /// Mantener la cadena activa.
    KeepActive,
    /// Cambiar a la rama candidata.
    Reorg,
    /// Rama con más trabajo pero demasiado profunda: entrar en modo seguro.
    SafeMode,
}

/// Decide entre la rama activa y una candidata (ambas desde el mismo ancestro).
pub fn choose(active: &Branch, candidate: &Branch, max_reorg_depth: u64) -> ForkDecision {
    let withheld = candidate.first_seen > active.first_seen.saturating_add(WITHHOLD_GRACE_SECS);
    let needed = if withheld {
        active.work.saturating_mul(U256::from(2u8))
    } else {
        active.work
    };
    if candidate.work <= needed {
        return ForkDecision::KeepActive;
    }
    if active.depth > max_reorg_depth {
        return ForkDecision::SafeMode;
    }
    ForkDecision::Reorg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(work: u64, depth: u64, seen: u64) -> Branch {
        Branch {
            work: U256::from(work),
            depth,
            first_seen: seen,
        }
    }

    #[test]
    fn rama_oculta_necesita_doble_trabajo() {
        let active = b(10, 10, 1_000);
        assert_eq!(
            choose(&active, &b(15, 15, 5_000), 20),
            ForkDecision::KeepActive
        );
        assert_eq!(choose(&active, &b(21, 21, 5_000), 20), ForkDecision::Reorg);
        assert_eq!(choose(&active, &b(11, 11, 1_010), 20), ForkDecision::Reorg);
    }

    /// La rama cuenta como oculta desde 121 s de retraso, no a los 120; y necesita **más** del doble.
    #[test]
    fn frontera_de_la_rama_oculta() {
        let active = b(10, 10, 1_000);
        for (trabajo, vista, espera) in [
            (11, 1_120, ForkDecision::Reorg),
            (11, 1_121, ForkDecision::KeepActive),
            (20, 1_121, ForkDecision::KeepActive),
            (21, 1_121, ForkDecision::Reorg),
        ] {
            assert_eq!(
                choose(&active, &b(trabajo, 10, vista), 20),
                espera,
                "trabajo {trabajo}, vista a los {vista}"
            );
        }
    }

    #[test]
    fn reorg_profunda_activa_modo_seguro() {
        assert_eq!(
            choose(&b(30, 25, 0), &b(31, 26, 0), 20),
            ForkDecision::SafeMode
        );
    }
}
