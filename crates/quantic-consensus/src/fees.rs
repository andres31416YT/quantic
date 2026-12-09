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

/// Objetivo de la tarifa base (S9): la mitad del límite duro vigente, en **bytes del bloque**.
///
/// Con un objetivo fijo de 6,4 MB y el límite en 4–5 MB, el objetivo nunca se alcanza y la base
/// queda en el mínimo: llenar bloques con spam cuesta ~2 QTIC cada 100 bloques. Con límite/2 la
/// base sube 1/8 por bloque lleno y el mismo ataque cuesta ~22.000 QTIC
/// (`simulacion-red/s9_costo_spam.py`). Contrapartida: con uso real cerca del objetivo, la
/// mediana tiende a quedar en la mitad del límite y el límite crece más despacio.
pub fn base_fee_target(hard_limit_bytes: u64) -> u64 {
    hard_limit_bytes / 2
}

/// Tarifa base del siguiente bloque. `used_bytes` y `target_bytes` son **bytes** del bloque
/// (no vbytes: con testigos ML-DSA-87 un bloque lleno de 4 MB tiene ~1,07 M vbytes y nunca
/// llegaría a un objetivo de 2 MB).
pub fn next_base_fee(base: u64, used_bytes: u64, target_bytes: u64) -> u64 {
    if target_bytes == 0 {
        return base.max(MIN_BASE_FEE);
    }
    let b = base as i128;
    let delta = b * (used_bytes as i128 - target_bytes as i128) / target_bytes as i128 / 8;
    // Con la base pequeña la división trunca a 0: sube al menos 1 sobre el objetivo y baja al
    // menos 1 bajo el objetivo. Sin el paso de bajada, tras un ataque la base quedaba pegada
    // en 8 con bloques vacíos (8 · 0,9999 / 8 trunca a 0) y nunca volvía al mínimo.
    let delta = match used_bytes.cmp(&target_bytes) {
        std::cmp::Ordering::Greater => delta.max(1),
        std::cmp::Ordering::Less => delta.min(-1),
        std::cmp::Ordering::Equal => delta,
    };
    let next = (b + delta).clamp(MIN_BASE_FEE as i128, u64::MAX as i128);
    next as u64
}

/// Reparte la tarifa de una transacción: (quemado, propina). `None` si no cubre la base.
/// Es la regla de la **mempool** para una tx suelta; el consenso mira el bloque entero
/// ([`split_block_fees`]).
pub fn split_fee(fee: u64, vsize: u64, base_fee: u64) -> Option<(u64, u64)> {
    let burn = vsize.checked_mul(base_fee)?;
    let tip = fee.checked_sub(burn)?;
    Some((burn, tip))
}

/// Reparte las tarifas de las tx no coinbase de un bloque (C10, desde L2-4): `(quemado,
/// propinas)` con `quemado = base · Σ vsize` **exacto** y `propinas = Σ tarifa − quemado`.
/// `None` si `Σ tarifa < base · Σ vsize` (`FeeBelowBase`). Una tx puede pagar menos que su
/// base si otra del mismo bloque (su hijo, o el minero con sus propinas) cubre la diferencia:
/// lo quemado por el bloque es el mismo que si cada una pagara lo suyo.
pub fn split_block_fees(
    txs: impl IntoIterator<Item = (u64, u64)>,
    base_fee: u64,
) -> Option<(u64, u64)> {
    let (fees, vsize) = txs
        .into_iter()
        .try_fold((0u64, 0u64), |(f, v), (fee, vs)| {
            Some((f.checked_add(fee)?, v.checked_add(vs)?))
        })?;
    split_fee(fees, vsize, base_fee)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quema_por_bloque() {
        // Todas pagan la base: igual que tx por tx.
        assert_eq!(
            split_block_fees([(500, 100), (300, 200)], 2),
            Some((600, 200))
        );
        // Un padre en 0 y un hijo que paga los dos.
        assert_eq!(
            split_block_fees([(0, 100), (700, 200)], 2),
            Some((600, 100))
        );
        // El total no alcanza.
        assert_eq!(split_block_fees([(0, 100), (599, 200)], 2), None);
        // Exacto: propinas 0.
        assert_eq!(split_block_fees([(0, 100), (600, 200)], 2), Some((600, 0)));
        // Bloque sin tx.
        assert_eq!(split_block_fees([], 7), Some((0, 0)));
        // Desbordes: no hay reparto.
        assert_eq!(split_block_fees([(u64::MAX, 1), (1, 1)], 1), None);
        assert_eq!(split_block_fees([(1, u64::MAX)], 2), None);
    }

    proptest::proptest! {
        /// Si cada tx paga su base, el reparto por bloque es idéntico a la suma tx por tx.
        #[test]
        fn por_bloque_igual_a_por_tx_si_todas_pagan(
            base in 1u64..10_000,
            txs in proptest::collection::vec((0u64..1_000_000, 1u64..200_000), 0..64),
        ) {
            let txs: Vec<(u64, u64)> = txs.into_iter().map(|(tip, vs)| (vs * base + tip, vs)).collect();
            let per_tx = txs.iter().try_fold((0u64, 0u64), |(b, t), &(f, v)| {
                let (bb, tt) = split_fee(f, v, base)?;
                Some((b + bb, t + tt))
            });
            proptest::prop_assert_eq!(split_block_fees(txs.iter().copied(), base), per_tx);
        }
    }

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
        let p = ChainParams::mainnet();
        assert_eq!(base_fee_target(p.min_block_bytes), 2_000_000);
        assert_eq!(base_fee_target(p.max_block_bytes), 4_000_000);
    }

    /// Tras un ataque, bloques vacíos devuelven la base al mínimo (antes quedaba en 8).
    #[test]
    fn bloques_vacios_vuelven_al_minimo() {
        let mut b = 25;
        for _ in 0..30 {
            b = next_base_fee(b, 400, 2_000_000);
        }
        assert_eq!(b, MIN_BASE_FEE);
        assert_eq!(next_base_fee(MIN_BASE_FEE, 0, 2_000_000), MIN_BASE_FEE);
    }

    /// Regresión del error de unidades: un bloque lleno de 4 MB con testigos ML-DSA-87 tiene
    /// ~1,07 M vbytes. Medido en bytes supera el objetivo de 2 MB y la base sube; si alguien
    /// vuelve a pasar vbytes, no sube y esta prueba falla.
    #[test]
    fn bloque_lleno_sube_la_base_en_bytes() {
        let target = base_fee_target(4_000_000);
        let (bytes, vbytes) = (4_000_000u64, 4_000_000u64 * 2_021 / 7_550);
        assert!(next_base_fee(800, bytes, target) > 800);
        assert!(
            next_base_fee(800, vbytes, target) < 800,
            "en vbytes no llega al objetivo"
        );
    }
}
