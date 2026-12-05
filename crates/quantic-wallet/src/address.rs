//! Direcciones: Bech32m(hrp, versión ‖ compromiso de 48 B). Ejemplo: `qtc1p…` (89 caracteres).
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
