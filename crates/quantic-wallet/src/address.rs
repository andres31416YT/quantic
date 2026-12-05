//! Direcciones: Bech32m(hrp, versión ‖ compromiso de 48 B). Ejemplo: `qt1q…` (88 caracteres en
//! mainnet, 89 en las redes de prueba). Empiezan con `q` porque el byte de versión 0x01 abre con
//! cinco bits en cero.
use bech32::{Bech32m, Hrp, primitives::decode::CheckedHrpstring};
use quantic_primitives::Hash48;

/// Versión de dirección (árbol de hojas v1).
pub const ADDRESS_VERSION: u8 = 1;

/// Codifica una dirección.
pub fn encode(hrp: &str, commitment: &Hash48) -> Option<String> {
    let hrp = Hrp::parse(hrp).ok()?;
    let data = [&[ADDRESS_VERSION][..], &commitment.0].concat();
    bech32::encode::<Bech32m>(hrp, &data).ok()
}

/// Decodifica exigiendo Bech32m, el hrp de la red y la versión conocida.
pub fn decode(hrp: &str, s: &str) -> Option<Hash48> {
    let c = CheckedHrpstring::new::<Bech32m>(s).ok()?;
    if c.hrp().as_str() != hrp {
        return None;
    }
    let data: Vec<u8> = c.byte_iter().collect();
    let (&v, rest) = data.split_first()?;
    if v != ADDRESS_VERSION {
        return None;
    }
    Hash48::from_slice(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantic_consensus::ChainParams;

    /// Bech32m solo garantiza detectar errores en cadenas de hasta 90 caracteres.
    #[test]
    fn largo_maximo_90() {
        for p in [
            ChainParams::mainnet(),
            ChainParams::testnet(),
            ChainParams::regtest(),
        ] {
            for byte in [0x00, 0xa5, 0xff] {
                let a = encode(p.hrp, &Hash48([byte; 48])).unwrap_or_default();
                assert!(a.starts_with(&format!("{}1", p.hrp)), "{a}");
                // hrp + "1" + 79 caracteres de datos (49 bytes) + 6 de suma de control.
                assert_eq!(a.len(), p.hrp.len() + 86, "{a}");
                assert!(a.len() <= 90, "{} mide {}", a, a.len());
                assert_eq!(decode(p.hrp, &a), Some(Hash48([byte; 48])));
            }
        }
    }
}
