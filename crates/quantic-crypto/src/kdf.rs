//! Derivación de llaves con KMAC256 (NIST SP 800-185).
//!
//! Toda derivación es **endurecida**: cada llave hija necesita la semilla secreta.
//! No existe "xpub" (una llave pública maestra que derive hijas), porque ML-DSA no admite
//! derivación pública y porque una xpub filtrada expone toda la cartera.
//!
//! La cartera recorre una ruta de niveles endurecidos (estilo BIP-44, `docs/cartera.md`):
//!
//! ```text
//! raíz  = KMAC256(K = semilla BIP-39 (64 B), S = "QTC-WALLET-MASTER-v1", X = "", L = 512)
//! hijo  = KMAC256(K = padre (64 B),          S = "QTC-WALLET-CKD-v1",    X = nivel (4 B, big-endian), L = 512)
//! llave = KMAC256(K = nodo hoja (64 B),      S = "QTC-WALLET-KEY-v1",    X = familia, L = 8·N)
//! ```
//!
//! Cada nivel entra en su propio paso, con su propia llave secreta de 512 bits. No hay BIP-32 ni
//! aritmética de curva: solo KMAC256.
use tiny_keccak::{Hasher, Kmac};
use zeroize::Zeroizing;

use crate::hash::tags;

/// Bit de nivel endurecido (`'` en la notación de rutas).
pub const HARDENED: u32 = 0x8000_0000;

/// KMAC256(llave, datos, L = N·8, personalización).
pub fn kmac256<const N: usize>(key: &[u8], custom: &[u8], data: &[u8]) -> Zeroizing<[u8; N]> {
    let mut k = Kmac::v256(key, custom);
    k.update(data);
    let mut out = Zeroizing::new([0u8; N]);
    k.finalize(&mut out[..]);
    out
}

/// Nodo raíz de la cartera desde la semilla BIP-39 (64 B).
pub fn wallet_master(seed: &[u8]) -> Zeroizing<[u8; 64]> {
    kmac256::<64>(seed, tags::WALLET_MASTER.as_bytes(), b"")
}

/// Hijo endurecido de `parent` en el nivel `level`. `None` si el nivel no está endurecido: no
/// hay derivación normal (no endurecida).
pub fn child(parent: &[u8; 64], level: u32) -> Option<Zeroizing<[u8; 64]>> {
    (level & HARDENED != 0)
        .then(|| kmac256::<64>(parent, tags::WALLET_CKD.as_bytes(), &level.to_be_bytes()))
}

/// Material de llave de `N` bytes de un nodo hoja para una familia (`"schnorr"`, `"mldsa"`,
/// `"slhdsa"`). El largo pedido también entra en KMAC: dos largos distintos dan salidas
/// independientes.
pub fn leaf_key<const N: usize>(node: &[u8; 64], family: &str) -> Zeroizing<[u8; N]> {
    kmac256::<N>(node, tags::WALLET_KEY.as_bytes(), family.as_bytes())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn solo_niveles_endurecidos() {
        let root = [7u8; 64];
        assert!(child(&root, 0).is_none());
        assert!(child(&root, HARDENED - 1).is_none());
        assert!(child(&root, HARDENED).is_some());
        assert!(child(&root, u32::MAX).is_some());
    }

    #[test]
    fn niveles_y_familias_independientes() {
        let root = [7u8; 64];
        let a = child(&root, HARDENED).unwrap();
        let b = child(&root, HARDENED | 1).unwrap();
        assert_ne!(a[..], b[..]);
        // El orden de los niveles importa.
        let ab = child(&a, HARDENED | 1).unwrap();
        let ba = child(&b, HARDENED).unwrap();
        assert_ne!(ab[..], ba[..]);
        let s = leaf_key::<32>(&a, "schnorr");
        let m = leaf_key::<32>(&a, "mldsa");
        assert_ne!(s[..], m[..]);
        // El largo pedido entra en KMAC: no es un prefijo del más largo.
        let long = leaf_key::<64>(&a, "schnorr");
        assert_ne!(s[..], long[..32]);
    }
}
