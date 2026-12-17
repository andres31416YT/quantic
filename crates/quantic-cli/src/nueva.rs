//! `new-wallet`: comprobar que la frase quedó anotada (3 palabras al azar).
use zeroize::Zeroizing;

/// Palabras que se piden para comprobar que la frase quedó anotada.
pub const PALABRAS_A_COMPROBAR: usize = 3;

/// 3 posiciones distintas en `0..n` a partir de bytes aleatorios, sin sesgo (se descartan los
/// bytes ≥ el mayor múltiplo de `n` que cabe en un byte). `None` si los bytes no alcanzan.
pub fn posiciones_de(bytes: &[u8], n: usize) -> Option<[usize; PALABRAS_A_COMPROBAR]> {
    if !(PALABRAS_A_COMPROBAR..=256).contains(&n) {
        return None;
    }
    let limite = 256 - 256 % n;
    let mut out = Vec::with_capacity(PALABRAS_A_COMPROBAR);
    for b in bytes {
        let b = usize::from(*b);
        if b >= limite {
            continue;
        }
        let p = b % n;
        if !out.contains(&p) {
            out.push(p);
            if out.len() == PALABRAS_A_COMPROBAR {
                out.sort_unstable();
                return out.try_into().ok();
            }
        }
    }
    None
}

/// 3 posiciones al azar (entropía del sistema) entre las `n` palabras.
pub fn posiciones_al_azar(n: usize) -> anyhow::Result<[usize; PALABRAS_A_COMPROBAR]> {
    let bytes = Zeroizing::new(quantic_crypto::rng::array::<64>()?);
    posiciones_de(&bytes[..], n)
        .ok_or_else(|| anyhow::anyhow!("no se pudieron elegir las palabras a comprobar"))
}

/// ¿Coinciden las respuestas (posición desde 0, palabra) con la frase? Sin distinguir
/// mayúsculas y sin crear copias de las palabras. `Err(n)`: la palabra n.º `n` (desde 1) no
/// coincide.
pub fn comprobar(frase: &str, respuestas: &[(usize, &str)]) -> Result<(), usize> {
    for (pos, r) in respuestas {
        let ok = frase
            .split_whitespace()
            .nth(*pos)
            .is_some_and(|w| w.eq_ignore_ascii_case(r.trim()));
        if !ok {
            return Err(pos + 1);
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn posiciones_distintas_y_sin_sesgo() {
        // 240 = 10·24 es el primer byte descartado con 24 palabras.
        assert_eq!(
            posiciones_de(&[240, 255, 0, 24, 1, 47, 2], 24),
            Some([0, 1, 23])
        );
        assert_eq!(
            posiciones_de(&[5, 5, 29], 24),
            None,
            "solo una posición distinta"
        );
        assert_eq!(posiciones_de(&[1, 2, 3], 2), None);
        for _ in 0..200 {
            let p = posiciones_al_azar(24).unwrap();
            assert!(p[0] < p[1] && p[1] < p[2] && p[2] < 24, "{p:?}");
        }
    }

    #[test]
    fn comprobar_palabras() {
        let f = "uno dos tres cuatro";
        assert_eq!(comprobar(f, &[(0, "uno"), (3, " CUATRO ")]), Ok(()));
        assert_eq!(comprobar(f, &[(0, "uno"), (2, "dos")]), Err(3));
        assert_eq!(comprobar(f, &[(9, "x")]), Err(10));
        assert_eq!(comprobar(f, &[(1, "")]), Err(2));
    }
}
