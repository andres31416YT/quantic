//! Bloqueos por tiempo (consenso).
//!
//! * **Absoluto** (IsFinalTx + BIP-113): una tx no coinbase es final si `lock_time == 0`, si
//!   `lock_time` es menor que la altura del bloque (cuando `lock_time < 500 000 000`) o que la
//!   mediana de los 11 tiempos anteriores (cuando es ≥ 500 000 000), o si todas sus entradas
//!   tienen `sequence == 0xFFFF_FFFF`.
//! * **Relativo** (BIP-68, para **todas** las versiones de tx): por entrada, con el bit 31 de
//!   `sequence` a 0, el bit 22 elige bloques (0) o unidades de 512 s (1) y los bits 0–15 dan
//!   el valor. Por bloques: `altura ≥ altura_moneda + valor`. Por tiempo:
//!   `MTP ≥ MTP(bloque anterior al de la moneda) + valor · 512`.
//!
//! "MTP" del bloque que se valida es la mediana de los tiempos de su padre y los 10 bloques
//! anteriores (la misma que acota `time` en el encabezado).
use quantic_primitives::{Hash48, Transaction};

/// Por debajo, `lock_time` es una altura; desde aquí, un tiempo Unix.
pub const LOCKTIME_THRESHOLD: u32 = 500_000_000;
/// `sequence` que no bloquea nada (y hace final la tx si todas las entradas lo tienen).
pub const SEQUENCE_FINAL: u32 = 0xFFFF_FFFF;
/// Bit 31: sin bloqueo relativo en esta entrada.
pub const SEQUENCE_DISABLE_FLAG: u32 = 1 << 31;
/// Bit 22: bloqueo relativo por tiempo (si no, por bloques).
pub const SEQUENCE_TYPE_FLAG: u32 = 1 << 22;
/// Bits 0–15: valor del bloqueo relativo.
pub const SEQUENCE_MASK: u32 = 0xFFFF;
/// Un valor de tiempo cuenta en unidades de 2^9 = 512 s.
pub const SEQUENCE_GRANULARITY: u32 = 9;

/// MTP de los bloques de una rama (la implementa `quantic-chainstate` con el índice).
pub trait MtpLookup {
    /// Mediana de los tiempos del ancestro a `height` de `tip` y sus 10 anteriores (menos si
    /// no hay tantos). `None` si `tip` no se conoce o `height` está por encima.
    fn median_time_past(&self, tip: &Hash48, height: u64) -> Option<u64>;
}

/// ¿Es final `tx` en un bloque de altura `height` cuyo MTP es `mtp`? La coinbase no pasa por
/// aquí: su `lock_time` es la altura y se comprueba aparte.
pub fn is_final(tx: &Transaction, height: u64, mtp: u64) -> bool {
    if tx.lock_time == 0 {
        return true;
    }
    let cutoff = if tx.lock_time < LOCKTIME_THRESHOLD {
        height
    } else {
        mtp
    };
    if u64::from(tx.lock_time) < cutoff {
        return true;
    }
    tx.inputs.iter().all(|i| i.sequence == SEQUENCE_FINAL)
}

/// Dónde se mide un bloqueo relativo: el bloque que se valida.
#[derive(Clone, Copy)]
pub struct LockPoint<'a> {
    /// Padre del bloque que se valida (punta de la rama).
    pub prev: Hash48,
    /// Altura del bloque que se valida.
    pub height: u64,
    /// MTP del bloque que se valida (la de su padre).
    pub mtp: u64,
    /// Para el MTP de bloques anteriores. Sin él, un bloqueo por tiempo de una moneda vieja
    /// no se puede comprobar y la tx no pasa.
    pub lookup: Option<&'a dyn MtpLookup>,
}

/// ¿Cumple `tx` sus bloqueos relativos? `coin_heights[i]` es la altura en que se creó la
/// moneda que gasta la entrada `i` (las del mismo bloque, o de la mempool, tienen la altura
/// del bloque que se valida).
pub fn sequence_locks_ok(tx: &Transaction, coin_heights: &[u64], at: &LockPoint<'_>) -> bool {
    if coin_heights.len() != tx.inputs.len() {
        return false;
    }
    for (i, &coin_h) in tx.inputs.iter().zip(coin_heights) {
        let seq = i.sequence;
        if seq & SEQUENCE_DISABLE_FLAG != 0 {
            continue;
        }
        let value = u64::from(seq & SEQUENCE_MASK);
        if seq & SEQUENCE_TYPE_FLAG != 0 {
            // MTP del bloque anterior al de la moneda. Si ese bloque es el padre del que se
            // valida (moneda del mismo bloque), es el MTP de este.
            let before = coin_h.saturating_sub(1);
            let coin_mtp = if before.saturating_add(1) >= at.height {
                Some(at.mtp)
            } else {
                at.lookup.and_then(|l| l.median_time_past(&at.prev, before))
            };
            let Some(coin_mtp) = coin_mtp else {
                return false;
            };
            if at.mtp < coin_mtp.saturating_add(value << SEQUENCE_GRANULARITY) {
                return false;
            }
        } else if at.height < coin_h.saturating_add(value) {
            return false;
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use quantic_primitives::{Hash48, OutPoint, TxIn, TxOut, Witness};

    use super::*;

    fn tx(lock_time: u32, seqs: &[u32]) -> Transaction {
        Transaction {
            version: 1,
            inputs: seqs
                .iter()
                .enumerate()
                .map(|(n, &sequence)| TxIn {
                    prevout: OutPoint {
                        txid: Hash48([n as u8; 48]),
                        vout: 0,
                    },
                    sequence,
                    witness: Witness::default(),
                })
                .collect(),
            outputs: vec![TxOut::pay(quantic_primitives::Amount(1), Hash48([9; 48]))],
            lock_time,
            extensions: Vec::new(),
        }
    }

    /// MTP de la altura `h` = 1000 · h (una cadena con un bloque cada 1000 s, sin desorden).
    struct Lineal;
    impl MtpLookup for Lineal {
        fn median_time_past(&self, _: &Hash48, h: u64) -> Option<u64> {
            Some(1000 * h)
        }
    }

    fn at(height: u64) -> LockPoint<'static> {
        LockPoint {
            prev: Hash48::ZERO,
            height,
            mtp: 1000 * (height - 1),
            lookup: Some(&Lineal),
        }
    }

    #[test]
    fn absoluto_por_altura_frontera() {
        let t = tx(100, &[0]);
        assert!(!is_final(&t, 99, 0));
        assert!(!is_final(&t, 100, 0), "lock_time == altura: todavía no");
        assert!(is_final(&t, 101, 0));
        assert!(is_final(&tx(0, &[0]), 0, 0), "lock_time 0 siempre es final");
    }

    #[test]
    fn absoluto_por_tiempo_usa_el_mtp_no_la_altura() {
        let t = tx(LOCKTIME_THRESHOLD + 50, &[0]);
        let lt = u64::from(LOCKTIME_THRESHOLD) + 50;
        assert!(!is_final(&t, u64::MAX, lt));
        assert!(is_final(&t, 0, lt + 1));
        // Justo bajo el umbral es altura.
        let t = tx(LOCKTIME_THRESHOLD - 1, &[0]);
        assert!(!is_final(&t, u64::from(LOCKTIME_THRESHOLD) - 1, u64::MAX));
        assert!(is_final(&t, u64::from(LOCKTIME_THRESHOLD), 0));
    }

    #[test]
    fn absoluto_todas_las_secuencias_finales_lo_anulan() {
        assert!(is_final(
            &tx(1_000, &[SEQUENCE_FINAL, SEQUENCE_FINAL]),
            1,
            0
        ));
        assert!(!is_final(
            &tx(1_000, &[SEQUENCE_FINAL, SEQUENCE_FINAL - 1]),
            1,
            0
        ));
    }

    #[test]
    fn relativo_por_bloques_frontera() {
        let t = tx(0, &[10]);
        assert!(!sequence_locks_ok(&t, &[100], &at(109)));
        assert!(sequence_locks_ok(&t, &[100], &at(110)));
        // Valor 0: la moneda del mismo bloque ya sirve.
        assert!(sequence_locks_ok(&tx(0, &[0]), &[50], &at(50)));
    }

    #[test]
    fn relativo_por_tiempo_frontera_de_512_s() {
        // Moneda a la altura 11: cuenta desde el MTP de la 10 = 10 000.
        let t = tx(0, &[SEQUENCE_TYPE_FLAG | 3]); // 1536 s
        let mut p = at(20);
        p.mtp = 10_000 + 1536 - 1;
        assert!(!sequence_locks_ok(&t, &[11], &p), "-1 s");
        p.mtp = 10_000 + 1536;
        assert!(sequence_locks_ok(&t, &[11], &p));
        p.mtp = 10_000 + 1536 - 512;
        assert!(!sequence_locks_ok(&t, &[11], &p), "-512 s");
    }

    #[test]
    fn relativo_bit_31_lo_desactiva_y_bits_fuera_de_mascara_no_cuentan() {
        let t = tx(0, &[SEQUENCE_DISABLE_FLAG | 0xFFFF]);
        assert!(sequence_locks_ok(&t, &[100], &at(100)));
        // Bits 16–21 y 23–30 no son parte del valor.
        let t = tx(0, &[0x003F_0000 | 0x7F80_0000 | 2]);
        assert!(!sequence_locks_ok(&t, &[100], &at(101)));
        assert!(sequence_locks_ok(&t, &[100], &at(102)));
    }

    #[test]
    fn relativo_mezclado_exige_todas_las_entradas() {
        let t = tx(0, &[5, SEQUENCE_TYPE_FLAG | 1, SEQUENCE_DISABLE_FLAG]);
        let h = [10, 10, 10];
        // Bloques: ≥ 15. Tiempo: MTP ≥ 9 000 + 512.
        let mut p = at(15);
        p.mtp = 9_511;
        assert!(!sequence_locks_ok(&t, &h, &p), "falta el de tiempo");
        p.mtp = 9_512;
        assert!(sequence_locks_ok(&t, &h, &p));
        let mut p = at(14);
        p.mtp = 1_000_000;
        assert!(!sequence_locks_ok(&t, &h, &p), "falta el de bloques");
    }

    #[test]
    fn relativo_moneda_del_mismo_bloque_usa_el_mtp_del_bloque() {
        let t = tx(0, &[SEQUENCE_TYPE_FLAG]);
        let p = LockPoint {
            lookup: None,
            ..at(30)
        };
        // Valor 0 por tiempo: vale sin consultar el índice.
        assert!(sequence_locks_ok(&t, &[30], &p));
        let t = tx(0, &[SEQUENCE_TYPE_FLAG | 1]);
        assert!(!sequence_locks_ok(&t, &[30], &p));
    }

    proptest::proptest! {
        /// Con la cadena creciendo (altura y MTP no bajan) un bloqueo nunca vuelve a cerrarse:
        /// la mempool solo necesita revalidar tras una reorganización.
        #[test]
        fn los_bloqueos_solo_se_aflojan_al_crecer_la_cadena(
            lock_time: u32,
            seqs in proptest::collection::vec(proptest::prelude::any::<u32>(), 1..4),
            back in proptest::collection::vec(0u64..40, 1..4),
            height in 41u64..1_000,
            mtp in 0u64..2_000_000_000,
            dh in 0u64..50,
            dm in 0u64..100_000,
        ) {
            let t = tx(lock_time, &seqs);
            if is_final(&t, height, mtp) {
                proptest::prop_assert!(is_final(&t, height + dh, mtp + dm));
            }
            let n = seqs.len().min(back.len());
            let t = tx(0, &seqs[..n]);
            let heights: Vec<u64> = back[..n].iter().map(|b| height - b).collect();
            let p = |h: u64, m: u64| LockPoint { prev: Hash48::ZERO, height: h, mtp: m, lookup: Some(&Lineal) };
            // MTP coherente con `Lineal` (1000 · h) para que las monedas viejas tengan MTP menor.
            let m0 = 1000 * (height - 1) + mtp % 1000;
            if sequence_locks_ok(&t, &heights, &p(height, m0)) {
                proptest::prop_assert!(sequence_locks_ok(&t, &heights, &p(height + dh, m0 + 1000 * dh + dm % 1000)));
            }
        }
    }

    #[test]
    fn relativo_por_tiempo_sin_indice_no_pasa() {
        let t = tx(0, &[SEQUENCE_TYPE_FLAG]);
        let p = LockPoint {
            lookup: None,
            ..at(30)
        };
        assert!(!sequence_locks_ok(&t, &[10], &p));
        assert!(
            !sequence_locks_ok(&t, &[], &at(30)),
            "alturas que no cuadran"
        );
    }
}
