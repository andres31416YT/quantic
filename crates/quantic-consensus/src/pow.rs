//! Objetivos de dificultad, trabajo acumulado y ajuste ASERT.
use quantic_primitives::Hash32;
use ruint::aliases::U256;

/// Convierte `bits` compacto en objetivo. `None` si es negativo o desborda.
pub fn target_from_bits(bits: u32) -> Option<U256> {
    let exp = bits >> 24;
    let mant = bits & 0x007f_ffff;
    if bits & 0x0080_0000 != 0 && mant != 0 {
        return None;
    }
    let m = U256::from(mant);
    if exp <= 3 {
        Some(m >> (8 * (3 - exp) as usize))
    } else {
        let shift = 8 * (exp - 3) as usize;
        if shift >= 256 || (mant != 0 && m.bit_len() + shift > 256) {
            return None;
        }
        Some(m << shift)
    }
}

/// Convierte objetivo en `bits` compacto.
pub fn bits_from_target(t: U256) -> u32 {
    let mut size = t.bit_len().div_ceil(8) as u32;
    let mut compact: u32 = if size <= 3 {
        (t.to::<u64>() << (8 * (3 - size))) as u32
    } else {
        (t >> (8 * (size - 3) as usize)).to::<u64>() as u32
    };
    if compact & 0x0080_0000 != 0 {
        compact >>= 8;
        size += 1;
    }
    compact | (size << 24)
}

/// Interpreta un hash SHA-256d como número little-endian (convención de Bitcoin).
pub fn hash_to_u256(h: &Hash32) -> U256 {
    U256::from_le_bytes(h.0)
}

/// ¿Cumple el hash el objetivo?
pub fn meets_target(h: &Hash32, target: U256) -> bool {
    hash_to_u256(h) <= target
}

/// Trabajo esperado de un bloque: 2^256 / (objetivo + 1).
pub fn block_work(target: U256) -> U256 {
    if target == U256::MAX {
        return U256::from(1u8);
    }
    (!target / (target + U256::from(1u8))) + U256::from(1u8)
}

/// ASERT (aserti3-2d, usado por Bitcoin Cash desde 2020): el objetivo se ajusta de forma
/// exponencial según cuánto se adelanta o atrasa la cadena respecto del bloque ancla.
/// Responde en cada bloque y no tiene la ventana fija que permite ataques de "time warp".
pub fn asert_next_target(
    anchor_target: U256,
    time_delta: i64,   // tiempo(padre) - tiempo(padre del ancla)
    height_delta: i64, // altura(padre) - altura(ancla)
    spacing: i64,
    half_life: i64,
    pow_limit: U256,
) -> U256 {
    // exponente en punto fijo 16.16
    let exponent: i64 = ((time_delta - spacing * (height_delta + 1)) * 65_536) / half_life;
    let shifts = exponent >> 16;
    let frac = (exponent & 0xffff) as u64;
    // 2^x ≈ 1 + 0.695502049x + 0.2262698x² + 0.0782318x³ (polinomio de aserti3-2d)
    let f = frac as u128;
    let factor: u128 = 65_536
        + ((195_766_423_245_049u128 * f
            + 971_821_376u128 * f * f
            + 5_127u128 * f * f * f
            + (1u128 << 47))
            >> 48);
    let mut next = anchor_target * U256::from(factor);
    if shifts > 0 && next.bit_len() + shifts as usize > 256 {
        return pow_limit;
    }
    next = if shifts < 0 {
        next >> (-shifts) as usize
    } else {
        next << shifts as usize
    };
    next >>= 16;
    if next == U256::ZERO {
        return U256::from(1u8);
    }
    next.min(pow_limit)
}

/// `bits` que nunca son válidos (`target_from_bits` los rechaza): se usan cuando falta un dato
/// para calcular la dificultad, así ningún encabezado puede cumplirla.
pub const INVALID_BITS: u32 = 0x0180_0001;

/// Lo que ASERT necesita de la cadena: el génesis y, desde la altura
/// `asert_launch_height`, la transición a la vida media normal.
///
/// * **Fase de arranque** (bloques 1 a `asert_launch_height`): ancla en el génesis (su hora;
///   objetivo `asert_anchor_bits` o, si la red no tiene, los `bits` del génesis) y vida media
///   `asert_launch_half_life`.
/// * **Fase normal** (desde `asert_launch_height + 1`): se vuelve a anclar en el bloque
///   `asert_launch_height` (sus `bits`, y la hora de su padre) con vida media `asert_half_life`.
///   El primer bloque de la fase normal recibe el mismo ajuste por bloque que cualquier otro:
///   la dificultad no salta en la transición.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AsertAnchor {
    /// Hora del génesis.
    pub genesis_time: u64,
    /// `bits` del génesis.
    pub genesis_bits: u32,
    /// Hora del bloque `asert_launch_height − 1`, cuando ya existe.
    pub launch_prev_time: Option<u64>,
    /// `bits` del bloque `asert_launch_height`, cuando ya existe.
    pub launch_bits: Option<u32>,
}

impl AsertAnchor {
    /// Ancla con solo el génesis.
    pub fn new(genesis_time: u64, genesis_bits: u32) -> Self {
        Self {
            genesis_time,
            genesis_bits,
            launch_prev_time: None,
            launch_bits: None,
        }
    }

    /// Anota un bloque de la cadena (en orden o no): guarda la hora del bloque
    /// `asert_launch_height − 1` y los `bits` del bloque `asert_launch_height`.
    pub fn observe(&mut self, p: &crate::ChainParams, height: u64, time: u64, bits: u32) {
        let h = p.asert_launch_height;
        if h == 0 {
            return;
        }
        if height + 1 == h {
            self.launch_prev_time = Some(time);
        }
        if height == h {
            self.launch_bits = Some(bits);
        }
    }
}

/// `bits` que debe llevar un bloque cuyo padre está a `parent_height` con hora `parent_time`.
/// `None` si falta un dato de la transición (la hora del bloque `asert_launch_height − 1` o los
/// `bits` del bloque `asert_launch_height`) o si un `bits` es inválido: el bloque no se puede
/// validar y se rechaza. Ver [`AsertAnchor`].
pub fn next_bits(
    p: &crate::ChainParams,
    a: &AsertAnchor,
    parent_height: u64,
    parent_time: u64,
) -> Option<u32> {
    if p.pow_no_retarget {
        return Some(p.pow_limit_bits);
    }
    let limit = target_from_bits(p.pow_limit_bits)?;
    let spacing = p.target_spacing as i64;
    let h = p.asert_launch_height;
    let (anchor, anchor_parent_time, height_delta, half_life) = if h == 0 || parent_height < h {
        // Fase de arranque (o red sin ella): el génesis es el ancla y su "padre" se toma un
        // intervalo antes, así una cadena en horario mantiene el objetivo del ancla.
        let bits = p.asert_anchor_bits.unwrap_or(a.genesis_bits);
        let half = if h == 0 {
            p.asert_half_life
        } else {
            p.asert_launch_half_life
        };
        (
            target_from_bits(bits)?,
            a.genesis_time as i64 - spacing,
            parent_height,
            half,
        )
    } else {
        (
            target_from_bits(a.launch_bits?)?,
            a.launch_prev_time? as i64,
            parent_height - h,
            p.asert_half_life,
        )
    };
    let next = asert_next_target(
        anchor,
        (parent_time as i64).saturating_sub(anchor_parent_time),
        height_delta.min(i64::MAX as u64) as i64,
        spacing,
        half_life as i64,
        limit,
    );
    Some(bits_from_target(next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_esperados_en_horario_y_regtest() {
        let mut p = crate::ChainParams::testnet();
        p.asert_launch_height = 0;
        p.asert_anchor_bits = Some(0x1c0f_ffff);
        let a = AsertAnchor::new(1_000, p.pow_limit_bits);
        let b = next_bits(&p, &a, 10, 1_000 + 10 * p.target_spacing).unwrap();
        assert_eq!(b, 0x1c0f_ffff);
        // Bloques el doble de lentos: el objetivo sube (más fácil).
        let slow = next_bits(&p, &a, 1_000, 1_000 + 2_000 * p.target_spacing).unwrap();
        assert!(target_from_bits(slow).unwrap() > target_from_bits(0x1c0f_ffff).unwrap());
        let r = crate::ChainParams::regtest();
        assert_eq!(
            next_bits(&r, &AsertAnchor::new(0, 1), 5, 1),
            Some(r.pow_limit_bits)
        );
    }

    /// Mainnet arranca con el ancla de 1 PH/s; testnet, con los `bits` del génesis.
    #[test]
    fn el_bloque_1_usa_el_ancla_de_la_red() {
        let m = crate::ChainParams::mainnet();
        let t = crate::ChainParams::testnet();
        let a = AsertAnchor::new(1_000_000, 0x1d00_ffff);
        assert_eq!(next_bits(&m, &a, 0, 1_000_000), Some(0x1a00_99b9));
        assert_eq!(next_bits(&t, &a, 0, 1_000_000), Some(0x1d00_ffff));
        // Aunque el bloque 1 llegue días después: su objetivo depende solo del génesis.
        assert_eq!(next_bits(&m, &a, 0, 1_000_000), Some(0x1a00_99b9));
    }

    /// En la fase normal, sin los datos de la transición no hay dificultad válida.
    #[test]
    fn sin_datos_de_la_transicion_no_hay_bits() {
        let p = crate::ChainParams::mainnet();
        let h = p.asert_launch_height;
        let mut a = AsertAnchor::new(1_000_000, 0x1d00_ffff);
        let t = 1_000_000 + h * p.target_spacing;
        assert!(
            next_bits(&p, &a, h - 1, t).is_some(),
            "el bloque H es de la fase 1"
        );
        assert_eq!(next_bits(&p, &a, h, t), None);
        a.observe(&p, h - 1, t - 120, 0x1a00_99b9);
        assert_eq!(next_bits(&p, &a, h, t), None);
        a.observe(&p, h, t, 0x1a00_99b9);
        // En horario: el bloque H+1 lleva los bits del bloque H.
        assert_eq!(next_bits(&p, &a, h, t), Some(0x1a00_99b9));
        assert!(target_from_bits(INVALID_BITS).is_none());
    }

    /// En la transición, un bloque con el mismo atraso recibe el mismo ajuste que con la vida
    /// media normal: no hay salto. Y un mismo atraso pesa 12 veces más en la fase de arranque.
    #[test]
    fn transicion_sin_salto() {
        let p = crate::ChainParams::mainnet();
        let h = p.asert_launch_height;
        let g = 1_000_000u64;
        let mut a = AsertAnchor::new(g, 0x1d00_ffff);
        // Cadena en horario hasta H − 1; el bloque H llega 600 s tarde.
        let t_prev = g + (h - 1) * 120;
        let t_h = t_prev + 720;
        let bits_h = next_bits(&p, &a, h - 1, t_prev).unwrap();
        assert_eq!(
            bits_h, 0x1a00_99b9,
            "en horario, el bloque H sigue en el ancla"
        );
        a.observe(&p, h - 1, t_prev, 0);
        a.observe(&p, h, t_h, bits_h);
        let bits_h1 = next_bits(&p, &a, h, t_h).unwrap();
        let base = target_from_bits(bits_h).unwrap();
        let lim = target_from_bits(p.pow_limit_bits).unwrap();
        let normal = asert_next_target(base, 720, 0, 120, p.asert_half_life as i64, lim);
        assert_eq!(bits_h1, bits_from_target(normal));
        // 600 s de atraso: 2^(600/43 200) ≈ +1 %, no 2^(600/3 600) ≈ +12 %.
        let r = target_from_bits(bits_h1).unwrap() * U256::from(1000u32) / base;
        assert!((1_005..=1_015).contains(&r.to::<u64>()), "{r}");
    }

    #[test]
    fn bits_ida_y_vuelta() {
        for bits in [0x1d00_ffffu32, 0x1b04_04cb, 0x207f_ffff] {
            let t = target_from_bits(bits).unwrap();
            assert_eq!(bits_from_target(t), bits);
        }
    }

    #[test]
    fn asert_en_horario_no_cambia() {
        let t = target_from_bits(0x1c0f_ffff).unwrap();
        let lim = target_from_bits(0x1d00_ffff).unwrap();
        // 100 bloques exactamente a tiempo: el objetivo se mantiene
        let n = asert_next_target(t, 120 * 101, 100, 120, 172_800, lim);
        assert_eq!(n, t);
        // cadena lenta (más tiempo): objetivo sube (más fácil)
        assert!(asert_next_target(t, 120 * 200, 100, 120, 172_800, lim) > t);
    }
}
