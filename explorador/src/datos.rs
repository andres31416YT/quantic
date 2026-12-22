//! Lo que el explorador calcula con lo que le da el nodo, sin red ni HTML: validación de lo que
//! escribe el visitante, dificultad, bytes de firma por esquema, minería fusionada, fechas y
//! páginas.
use quantic_crypto::{mldsa, schnorr};
use quantic_primitives::AuxPow;
use sha2::{Digest, Sha256};

/// Largo de un hash de bloque o de un txid en hexadecimal (SHA3-384, 48 bytes).
pub const LARGO_HASH: usize = 96;
/// Cifras de una altura como mucho (`u64::MAX` tiene 20).
const MAX_CIFRAS: usize = 20;

/// Cada `firma_i` de la hoja de política: llave Schnorr, llave ML-DSA-87, firma Schnorr y firma
/// ML-DSA-87, en ese orden (`quantic-script`, `verify_policy`).
const ITEM_POLITICA: usize = schnorr::PK_LEN + mldsa::PK_LEN + schnorr::SIG_LEN + mldsa::SIG_LEN;

/// Un hash de bloque o un txid: exactamente 96 cifras hexadecimales. Devuelve el texto en
/// minúsculas, que es como lo escribe el nodo; cualquier otra cosa, `None`.
pub fn es_hash(s: &str) -> Option<String> {
    (s.len() == LARGO_HASH && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| s.to_ascii_lowercase())
}

/// Una altura: de 1 a 20 cifras decimales que caben en un `u64`. Sin signo, espacios ni nada más.
pub fn es_altura(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > MAX_CIFRAS || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Objetivo compacto (`nBits`) como número de coma flotante: mantisa · 256^(exponente − 3).
fn objetivo(bits: u32) -> f64 {
    let exponente = i32::try_from(bits >> 24).unwrap_or(0);
    let mantisa = f64::from(bits & 0x007f_ffff);
    mantisa * 256f64.powi(exponente - 3)
}

/// Dificultad: cuántas veces más difícil que el límite de la red (`pow_limit_bits`, dificultad 1).
/// Es solo para mostrar; el consenso usa los enteros.
pub fn dificultad(bits: u32, limite: u32) -> f64 {
    let o = objetivo(bits);
    if o > 0.0 { objetivo(limite) / o } else { 0.0 }
}

/// Bytes de datos del testigo de una entrada, por esquema. Sin los prefijos de longitud.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Firmas {
    /// Firmas Schnorr (BIP-340).
    pub schnorr: usize,
    /// Firmas ML-DSA-87.
    pub mldsa: usize,
    /// Firmas SLH-DSA (hoja de recuperación).
    pub slhdsa: usize,
    /// El resto: hoja, prueba de Merkle, llaves públicas, preimagen y selector.
    pub resto: usize,
}

impl Firmas {
    /// Todo el testigo.
    pub fn total(&self) -> usize {
        self.schnorr + self.mldsa + self.slhdsa + self.resto
    }
}

impl std::ops::AddAssign for Firmas {
    fn add_assign(&mut self, o: Self) {
        self.schnorr += o.schnorr;
        self.mldsa += o.mldsa;
        self.slhdsa += o.slhdsa;
        self.resto += o.resto;
    }
}

/// Reparte el testigo de una entrada según la versión de su hoja (el primer byte del primer
/// elemento), con las formas exactas que exige el consenso:
///
/// - hoja A (0x01): `[hoja, prueba, σ_schnorr ‖ σ_mldsa]`;
/// - hoja B (0x02): `[hoja, prueba, σ_slh]`;
/// - hoja de política (0x03): `[hoja, prueba, preimagen, selector, firma_1 … firma_k]`.
///
/// Lo que no tiene una de esas formas (la coinbase, una versión desconocida) cuenta como resto.
pub fn firmas(testigo: &[Vec<u8>]) -> Firmas {
    let total: usize = testigo.iter().map(Vec::len).sum();
    let mut f = Firmas::default();
    match (testigo.first().and_then(|h| h.first()), testigo) {
        (Some(0x01), [_, _, sig]) if sig.len() == schnorr::SIG_LEN + mldsa::SIG_LEN => {
            f.schnorr = schnorr::SIG_LEN;
            f.mldsa = mldsa::SIG_LEN;
        }
        (Some(0x02), [_, _, sig]) => f.slhdsa = sig.len(),
        (Some(0x03), [_, _, _, _, items @ ..])
            if items.iter().all(|i| i.len() == ITEM_POLITICA) =>
        {
            f.schnorr = items.len() * schnorr::SIG_LEN;
            f.mldsa = items.len() * mldsa::SIG_LEN;
        }
        _ => {}
    }
    f.resto = total - f.schnorr - f.mldsa - f.slhdsa;
    f
}

/// La minería fusionada de un bloque, lista para mostrar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fusionada {
    /// Hash del bloque de Bitcoin (SHA-256d del encabezado, en el orden en que se muestra).
    pub hash_bitcoin: String,
    /// Versión del encabezado de Bitcoin.
    pub version: u32,
    /// Bloque anterior de Bitcoin.
    pub anterior: String,
    /// Raíz de Merkle del bloque de Bitcoin.
    pub merkle: String,
    /// Hora del bloque de Bitcoin (segundos Unix).
    pub tiempo: u32,
    /// Objetivo compacto del bloque de Bitcoin.
    pub bits: u32,
    /// Nonce del bloque de Bitcoin.
    pub nonce: u32,
    /// Bytes de la coinbase de Bitcoin.
    pub bytes_coinbase: usize,
    /// Niveles de la rama de Merkle de esa coinbase.
    pub niveles: usize,
}

fn u32_le(b: &[u8]) -> u32 {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[..4]);
    u32::from_le_bytes(a)
}

/// Un hash de Bitcoin se muestra con los bytes al revés.
fn al_reves(b: &[u8]) -> String {
    let mut v = b.to_vec();
    v.reverse();
    hex::encode(v)
}

/// Lee el encabezado de Bitcoin (80 bytes) de la AuxPoW.
pub fn fusionada(a: &AuxPow) -> Fusionada {
    let h = &a.parent_header;
    let hash = Sha256::digest(Sha256::digest(h));
    Fusionada {
        hash_bitcoin: al_reves(&hash),
        version: u32_le(&h[0..4]),
        anterior: al_reves(&h[4..36]),
        merkle: al_reves(&h[36..68]),
        tiempo: u32_le(&h[68..72]),
        bits: u32_le(&h[72..76]),
        nonce: u32_le(&h[76..80]),
        bytes_coinbase: a.parent_coinbase.len(),
        niveles: a.coinbase_branch.len(),
    }
}

/// Fecha UTC de una hora Unix, `AAAA-MM-DD hh:mm:ss UTC`.
pub fn fecha(t: u64) -> String {
    let dias = i64::try_from(t / 86_400).unwrap_or(i64::MAX / 2);
    let s = t % 86_400;
    // Días desde 1970-01-01 a fecha civil (algoritmo de Howard Hinnant, `civil_from_days`).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        s / 3_600,
        s / 60 % 60,
        s % 60
    )
}

/// Página `pedida` (desde 1) de `total` elementos, `por_pagina` en cada una: el rango de índices
/// y cuántas páginas hay. `None` si la página no existe. Sin elementos hay una página, vacía.
pub fn pagina(total: usize, por_pagina: usize, pedida: usize) -> Option<(usize, usize, usize)> {
    let paginas = total.div_ceil(por_pagina).max(1);
    if pedida == 0 || pedida > paginas {
        return None;
    }
    let desde = (pedida - 1) * por_pagina;
    Some((desde, (desde + por_pagina).min(total), paginas))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::float_cmp)]
mod tests {
    use super::*;

    #[test]
    fn solo_pasan_hashes_y_alturas_bien_escritos() {
        let h = "aB".repeat(48);
        assert_eq!(es_hash(&h).unwrap(), "ab".repeat(48));
        for malo in [
            "",
            "ab",
            &"ab".repeat(47),
            &"ab".repeat(49),
            &format!("{}zz", "ab".repeat(47)),
            &format!("<{}", "a".repeat(95)),
            &format!(" {}", "a".repeat(95)),
            &format!("{}é", "a".repeat(94)),
        ] {
            assert_eq!(es_hash(malo), None, "{malo}");
        }
        assert_eq!(es_altura("0"), Some(0));
        assert_eq!(es_altura("18446744073709551615"), Some(u64::MAX));
        for malo in [
            "",
            "-1",
            "+1",
            " 1",
            "1 ",
            "1e3",
            "0x10",
            "18446744073709551616",
            "000000000000000000001",
            "١",
        ] {
            assert_eq!(es_altura(malo), None, "{malo}");
        }
    }

    #[test]
    fn dificultad_contra_el_limite() {
        assert_eq!(dificultad(0x1d00_ffff, 0x1d00_ffff), 1.0);
        // Un objetivo 256 veces menor es 256 veces más difícil.
        assert_eq!(dificultad(0x1c00_ffff, 0x1d00_ffff), 256.0);
        assert_eq!(dificultad(0x1d00_7fff, 0x1d00_ffff), 65_535.0 / 32_767.0);
        assert_eq!(dificultad(0, 0x1d00_ffff), 0.0);
    }

    fn sig_hibrida() -> Vec<u8> {
        vec![7; schnorr::SIG_LEN + mldsa::SIG_LEN]
    }

    #[test]
    fn firmas_por_esquema() {
        // Hoja A: hoja (versión + llaves), prueba vacía, firma híbrida.
        let hoja = [&[0x01u8][..], &[1; schnorr::PK_LEN + mldsa::PK_LEN]].concat();
        let f = firmas(&[hoja.clone(), vec![], sig_hibrida()]);
        assert_eq!((f.schnorr, f.mldsa, f.slhdsa), (64, 4627, 0));
        assert_eq!(f.resto, hoja.len());
        assert_eq!(f.total(), hoja.len() + 64 + 4627);
        // Hoja de política 2-de-3: dos firmas completas, cada una con sus llaves.
        let item = vec![9; ITEM_POLITICA];
        let f = firmas(&[
            vec![0x03, 1, 2],
            vec![5; 48],
            vec![],
            vec![3, 0],
            item.clone(),
            item,
        ]);
        assert_eq!((f.schnorr, f.mldsa), (128, 2 * 4627));
        assert_eq!(f.resto, 3 + 48 + 2 + 2 * (32 + 2592));
        // Hoja B: la firma SLH-DSA entera.
        let f = firmas(&[vec![0x02, 1], vec![], vec![4; 29_792]]);
        assert_eq!((f.schnorr, f.mldsa, f.slhdsa, f.resto), (0, 0, 29_792, 2));
        // Lo que no tiene la forma exacta no se cuenta como firma.
        for t in [
            vec![],
            vec![vec![0x01], vec![], vec![7; 100]],
            vec![vec![0x01], vec![], sig_hibrida(), vec![]],
            vec![vec![0x03], vec![], vec![], vec![1, 0], vec![9; 10]],
            vec![vec![0x09], vec![], sig_hibrida()],
        ] {
            let f = firmas(&t);
            assert_eq!(f.schnorr + f.mldsa + f.slhdsa, 0, "{}", t.len());
            assert_eq!(f.total(), t.iter().map(Vec::len).sum::<usize>());
        }
    }

    #[test]
    fn lee_el_encabezado_de_bitcoin() {
        // Encabezado del bloque 1 de Bitcoin.
        let h = hex::decode(
            "010000006fe28c0ab6f1b372c1a6a246ae63f74f931e8365e15a089c68d6190000000000982051fd\
             1e4ba744bbbe680e1fee14677ba1a3c3540bf7b1cdb606e857233e0e61bc6649ffff001d01e36299",
        )
        .unwrap();
        let a = AuxPow {
            parent_coinbase: vec![0; 120],
            coinbase_branch: vec![],
            parent_header: h.try_into().unwrap(),
        };
        let f = fusionada(&a);
        assert_eq!(
            f.hash_bitcoin,
            "00000000839a8e6886ab5951d76f411475428afc90947ee320161bbf18eb6048"
        );
        assert_eq!(
            f.anterior,
            "000000000019d6689c085ae165831e934ff763ae46a2a6c172b3f1b60a8ce26f"
        );
        assert_eq!(f.version, 1);
        assert_eq!(f.tiempo, 1_231_469_665);
        assert_eq!(f.bits, 0x1d00_ffff);
        assert_eq!(f.nonce, 2_573_394_689);
        assert_eq!((f.bytes_coinbase, f.niveles), (120, 0));
    }

    #[test]
    fn fechas_en_utc() {
        assert_eq!(fecha(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(fecha(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(fecha(1_231_469_665), "2009-01-09 02:54:25 UTC");
        assert_eq!(fecha(4_102_444_799), "2099-12-31 23:59:59 UTC");
    }

    #[test]
    fn paginas() {
        assert_eq!(pagina(0, 25, 1), Some((0, 0, 1)));
        assert_eq!(pagina(0, 25, 2), None);
        assert_eq!(pagina(60, 25, 1), Some((0, 25, 3)));
        assert_eq!(pagina(60, 25, 3), Some((50, 60, 3)));
        assert_eq!(pagina(60, 25, 4), None);
        assert_eq!(pagina(60, 25, 0), None);
        assert_eq!(pagina(50, 25, 2), Some((25, 50, 2)));
    }
}
