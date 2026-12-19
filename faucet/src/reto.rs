//! Captcha sin terceros: el navegador resuelve una prueba de trabajo antes de pedir.
//!
//! Se busca un `nonce` tal que `SHA-256("<reto>:<dirección>:<nonce>")` empiece con cierta
//! cantidad de bits en cero. El reto lleva un HMAC (no hay que guardarlo), vence, vale para una
//! sola IP y se usa una sola vez. No distingue a una persona de un programa: encarece pedir en
//! masa.
use std::collections::HashMap;

use hmac::Mac;

use crate::hmac;

/// Vida de un reto (segundos).
pub const VIDA: u64 = 600;

/// Emite y comprueba retos. La clave es nueva en cada arranque: reiniciar invalida los retos
/// pendientes, no los topes.
pub struct Retos {
    clave: [u8; 32],
    bits: u32,
    usados: HashMap<[u8; 16], u64>,
}

impl Retos {
    /// Retos de `bits` de dificultad.
    pub fn new(bits: u32) -> anyhow::Result<Self> {
        Ok(Self {
            clave: quantic_crypto::rng::array()?,
            bits,
            usados: HashMap::new(),
        })
    }

    /// Reto nuevo para `ip`.
    pub fn emitir(&self, ahora: u64, ip: &str) -> anyhow::Result<String> {
        let vence = ahora.saturating_add(VIDA).to_be_bytes();
        let azar = quantic_crypto::rng::array::<16>()?;
        let mac = hmac(&self.clave, &[&vence, &azar, ip.as_bytes()]).finalize();
        Ok(hex::encode([&vence[..], &azar, &mac.into_bytes()].concat()))
    }

    /// Comprueba la solución y gasta el reto.
    pub fn comprobar(
        &mut self,
        ahora: u64,
        ip: &str,
        direccion: &str,
        reto: &str,
        nonce: u64,
    ) -> bool {
        let mut b = [0u8; 56];
        // Solo minúsculas: el mismo reto escrito de otra forma no es otro trabajo.
        if hex::decode_to_slice(reto, &mut b).is_err() || hex::encode(b) != reto {
            return false;
        }
        let (mut vence, mut azar) = ([0u8; 8], [0u8; 16]);
        vence.copy_from_slice(&b[..8]);
        azar.copy_from_slice(&b[8..24]);
        let mac = hmac(&self.clave, &[&vence, &azar, ip.as_bytes()]);
        let vence = u64::from_be_bytes(vence);
        if mac.verify_slice(&b[24..]).is_err() || ahora >= vence {
            return false;
        }
        let h = quantic_crypto::hash::sha256(format!("{reto}:{direccion}:{nonce}").as_bytes());
        if bits_en_cero(&h) < self.bits {
            return false;
        }
        self.usados.retain(|_, v| ahora < *v);
        self.usados.insert(azar, vence).is_none()
    }
}

/// Bits en cero al principio.
pub fn bits_en_cero(h: &[u8]) -> u32 {
    let ceros = h.iter().take_while(|b| **b == 0).count();
    8 * ceros as u32 + h.get(ceros).map_or(0, |b| b.leading_zeros())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn un_reto_sirve_una_vez_para_su_ip_y_direccion() {
        let mut r = Retos::new(8).unwrap();
        let reto = r.emitir(1_000, "ip").unwrap();
        let resolver = |d: &str| {
            (0u64..)
                .find(|n| {
                    let t = format!("{reto}:{d}:{n}");
                    bits_en_cero(&quantic_crypto::hash::sha256(t.as_bytes())) >= 8
                })
                .unwrap()
        };
        let n = resolver("rqt1a");
        let malo = (0u64..)
            .find(|n| {
                let t = format!("{reto}:rqt1a:{n}");
                bits_en_cero(&quantic_crypto::hash::sha256(t.as_bytes())) < 8
            })
            .unwrap();
        assert!(
            !r.comprobar(1_001, "ip", "rqt1a", &reto, malo),
            "sin trabajo"
        );
        assert!(!r.comprobar(1_001, "otra", "rqt1a", &reto, n), "otra IP");
        assert!(
            !r.comprobar(1_000 + VIDA, "ip", "rqt1a", &reto, n),
            "vencido"
        );
        assert!(!r.comprobar(1_001, "ip", "rqt1a", &reto.to_uppercase(), n));
        let mut falso = reto.clone();
        falso.replace_range(0..2, "ff");
        assert!(!r.comprobar(1_001, "ip", "rqt1a", &falso, n), "alterado");
        assert!(!r.comprobar(1_001, "ip", "rqt1a", "zz", n));
        assert!(r.comprobar(1_001, "ip", "rqt1a", &reto, n));
        assert!(!r.comprobar(1_002, "ip", "rqt1a", &reto, n), "repetido");
        let otro = resolver("rqt1b");
        assert!(!r.comprobar(1_002, "ip", "rqt1b", &reto, otro), "repetido");
    }

    #[test]
    fn cuenta_bits() {
        assert_eq!(bits_en_cero(&[0, 0, 0x10]), 19);
        assert_eq!(bits_en_cero(&[0x80]), 0);
        assert_eq!(bits_en_cero(&[0, 0]), 16);
    }
}
