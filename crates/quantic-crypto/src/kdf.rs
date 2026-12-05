//! Derivación de llaves con KMAC256 (NIST SP 800-185).
//!
//! Toda derivación es **endurecida**: cada llave hija necesita la semilla secreta.
//! No existe "xpub" (una llave pública maestra que derive hijas), porque ML-DSA no admite
//! derivación pública y porque una xpub filtrada expone toda la cartera.
use tiny_keccak::{Hasher, Kmac};
use zeroize::Zeroizing;

/// KMAC256(llave, datos, L = N·8, personalización).
pub fn kmac256<const N: usize>(key: &[u8], custom: &[u8], data: &[u8]) -> Zeroizing<[u8; N]> {
    let mut k = Kmac::v256(key, custom);
    k.update(data);
    let mut out = Zeroizing::new([0u8; N]);
    k.finalize(&mut out[..]);
    out
}

/// Deriva material para la ruta `cuenta / rama / índice` y un propósito.
/// `purpose` separa la llave Schnorr, la semilla ML-DSA y la semilla SLH-DSA.
pub fn derive<const N: usize>(master: &[u8], purpose: &str, path: &[u32]) -> Zeroizing<[u8; N]> {
    let mut data = Vec::with_capacity(4 * path.len() + purpose.len());
    data.extend_from_slice(purpose.as_bytes());
    for p in path {
        data.extend_from_slice(&p.to_be_bytes());
    }
    kmac256::<N>(master, b"Quantic wallet v1", &data)
}
