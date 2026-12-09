//! Funciones hash.
//!
//! * SHA3-384 para todo lo que identifica datos (txid, bloques, Merkle, compromisos):
//!   192 bits de resistencia a colisiones clásica, ~128 bits frente a búsqueda cuántica.
//! * SHA-256d solo para la prueba de trabajo (compatibilidad con mineros de Bitcoin).
use quantic_primitives::{Hash32, Hash48};
use sha2::Sha256;
use sha3::{Digest, Sha3_256, Sha3_384};

/// SHA3-384 de `data`.
pub fn sha3_384(data: &[u8]) -> Hash48 {
    let mut h = [0u8; 48];
    h.copy_from_slice(&Sha3_384::digest(data));
    Hash48(h)
}

/// SHA3-256 de `data` (hashlock `0x01` de la hoja de política).
pub fn sha3_256(data: &[u8]) -> [u8; 32] {
    Sha3_256::digest(data).into()
}

/// SHA-256 simple de `data` (hashlock `0x02` de la hoja de política: el mismo que usa un HTLC de
/// Bitcoin con `OP_SHA256`, para intercambios atómicos entre las dos cadenas).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Hash con separación de dominio: SHA3-384( len(tag) ‖ tag ‖ partes… ).
/// Cada uso tiene su etiqueta, de modo que un hash de un contexto nunca vale en otro.
pub fn tagged(tag: &str, parts: &[&[u8]]) -> Hash48 {
    let mut d = Sha3_384::new();
    // Las etiquetas son constantes cortas (< 256 bytes); se trunca por seguridad de tipos.
    d.update([tag.len().min(255) as u8]);
    d.update(tag.as_bytes());
    for p in parts {
        d.update(p);
    }
    let mut h = [0u8; 48];
    h.copy_from_slice(&d.finalize());
    Hash48(h)
}

/// SHA-256 doble (prueba de trabajo y estructuras de Bitcoin).
pub fn sha256d(data: &[u8]) -> Hash32 {
    let first = Sha256::digest(data);
    let mut h = [0u8; 32];
    h.copy_from_slice(&Sha256::digest(first));
    Hash32(h)
}

/// Etiquetas de dominio usadas en todo el protocolo. Cambiar una es un hard fork.
pub mod tags {
    /// Id de transacción.
    pub const TXID: &str = "Quantic/txid";
    /// Id de transacción con testigo.
    pub const WTXID: &str = "Quantic/wtxid";
    /// Id de bloque.
    pub const BLOCK: &str = "Quantic/block";
    /// Nodo interno de árbol Merkle de transacciones.
    pub const MERKLE: &str = "Quantic/merkle";
    /// Hoja de gasto.
    pub const LEAF: &str = "Quantic/leaf";
    /// Nodo interno del árbol de hojas.
    pub const BRANCH: &str = "Quantic/branch";
    /// Mensaje firmado por una entrada.
    pub const SIGHASH: &str = "Quantic/sighash";
    /// Mensaje firmado por los custodios de checkpoints.
    pub const CHECKPOINT: &str = "Quantic/checkpoint";
    /// Compromiso de commit-reveal.
    pub const COMMIT: &str = "Quantic/commit";
    /// Clave de commit-reveal: identifica la hoja sin revelarla.
    pub const COMMIT_KEY: &str = "Quantic/commit-key";
    /// Hash de una llave híbrida dentro de la hoja de política (0x03): la hoja guarda el hash,
    /// no la llave, y las llaves de quien no firma nunca se publican.
    pub const POLICY_KEY: &str = "QTC-POLICY-KEY-v1";
    /// Mensaje firmado por una entrada de una tx de versión ≥ 2 (L2-5): cubre también las
    /// extensiones. Separado de [`SIGHASH`]: una firma de versión 1 nunca vale en una versión
    /// ≥ 2, ni al revés.
    pub const SIGHASH_EXT: &str = "QTC-SH-EXT-v1";
}

/// Raíz Merkle con separación de dominio y sin la ambigüedad de duplicar el último
/// elemento (CVE-2012-2459 de Bitcoin): un número impar de nodos se promociona tal cual.
pub fn merkle_root(leaves: &[Hash48]) -> Hash48 {
    if leaves.is_empty() {
        return Hash48::ZERO;
    }
    let mut level: Vec<Hash48> = leaves.to_vec();
    while level.len() > 1 {
        let mut next = Vec::with_capacity(level.len().div_ceil(2));
        for pair in level.chunks(2) {
            match pair {
                [a, b] => next.push(tagged(tags::MERKLE, &[&a.0, &b.0])),
                [a] => next.push(*a),
                _ => {}
            }
        }
        level = next;
    }
    level.first().copied().unwrap_or(Hash48::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha3_384_vector_vacio() {
        // NIST FIPS 202, SHA3-384("")
        assert_eq!(
            sha3_384(b"").to_string(),
            "0c63a75b845e4f7d01107d852e4c2485c51a50aaaa94fc61995e71bbee983a2ac3713831264adb47fb6bd1e058d5f004"
        );
    }

    #[test]
    fn sha3_256_y_sha256_vacios() {
        // FIPS 202 SHA3-256("") y FIPS 180-4 SHA-256("").
        assert_eq!(
            hex::encode(sha3_256(b"")),
            "a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a"
        );
        assert_eq!(
            hex::encode(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn merkle_sin_duplicado() {
        let a = sha3_384(b"a");
        let b = sha3_384(b"b");
        let c = sha3_384(b"c");
        assert_ne!(merkle_root(&[a, b, c]), merkle_root(&[a, b, c, c]));
    }
}
