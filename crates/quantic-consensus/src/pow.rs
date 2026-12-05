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

/// `bits` que debe llevar un bloque cuyo padre está a `parent_height` con hora `parent_time`.
/// El ancla de ASERT es el génesis (altura 0, hora `anchor_time`, objetivo `anchor_bits`); su
/// "padre" se toma un intervalo antes, así una cadena en horario mantiene el objetivo del ancla.
pub fn expected_bits(
    p: &crate::ChainParams,
    anchor_time: u64,
    anchor_bits: u32,
    parent_height: u64,
    parent_time: u64,
) -> u32 {
    if p.pow_no_retarget {
        return p.pow_limit_bits;
    }
    let (Some(limit), Some(anchor)) = (
        target_from_bits(p.pow_limit_bits),
        target_from_bits(anchor_bits),
    ) else {
        return p.pow_limit_bits;
    };
    let spacing = p.target_spacing as i64;
    let anchor_parent_time = anchor_time as i64 - spacing;
    let next = asert_next_target(
        anchor,
        (parent_time as i64).saturating_sub(anchor_parent_time),
        parent_height.min(i64::MAX as u64) as i64,
        spacing,
        p.asert_half_life as i64,
        limit,
    );
    bits_from_target(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_esperados_en_horario_y_regtest() {
        let p = crate::ChainParams::mainnet();
        let b = expected_bits(&p, 1_000, 0x1c0f_ffff, 10, 1_000 + 10 * p.target_spacing);
        assert_eq!(b, 0x1c0f_ffff);
        // Bloques el doble de lentos: el objetivo sube (más fácil).
        let slow = expected_bits(
            &p,
            1_000,
            0x1c0f_ffff,
            1_000,
            1_000 + 2_000 * p.target_spacing,
        );
        assert!(target_from_bits(slow).unwrap() > target_from_bits(0x1c0f_ffff).unwrap());
        let r = crate::ChainParams::regtest();
        assert_eq!(expected_bits(&r, 0, 1, 5, 1), r.pow_limit_bits);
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
