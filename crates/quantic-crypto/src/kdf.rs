//! KMAC256 (NIST SP 800-185), usado por el transporte P2P cifrado.
//!
//! La cartera no deriva con KMAC256: usa SLIP-0021 y SLIP-0027 (`slip21.rs`, `docs/cartera.md`).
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
