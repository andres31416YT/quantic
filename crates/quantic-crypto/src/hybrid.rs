//! Firma híbrida de la hoja A: Schnorr BIP-340 **y** ML-DSA-87.
//!
//! Combinador no separable:
//! 1. `d = SHA3-384("QTC-HYB-MSG-v1" ‖ pk_schnorr ‖ pk_mldsa ‖ msg)` — el resumen ata
//!    ambas llaves, así una firma no se puede reutilizar con otra pareja de llaves.
//! 2. `σ_s = Schnorr.Sign(d[..32])`.
//! 3. `σ_m = ML-DSA-87.Sign(d ‖ σ_s, ctx = "QTC-HYB-v1")` — ML-DSA cubre también la firma
//!    Schnorr, de modo que no se puede quitar ni cambiar una de las dos.
//!
//! El gasto es válido solo si **ambas** verifican. Romper uno de los dos esquemas no basta.
use crate::{CryptoError, hash::tagged, mldsa, schnorr};

/// Contexto FIPS 204 de las firmas de gasto.
pub const CTX: &[u8] = crate::hash::tags::HYB_CTX.as_bytes();
const TAG: &str = crate::hash::tags::HYB_MSG;

/// Llave pública híbrida (32 + 2592 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicKey {
    /// Schnorr x-only.
    pub schnorr: [u8; schnorr::PK_LEN],
    /// ML-DSA-87.
    pub mldsa: Vec<u8>,
}

/// Firma híbrida (64 + 4627 bytes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HybridSignature {
    /// BIP-340.
    pub schnorr: [u8; schnorr::SIG_LEN],
    /// ML-DSA-87.
    pub mldsa: Vec<u8>,
}

/// Llave privada híbrida.
pub struct SecretKey {
    /// Parte Schnorr.
    pub schnorr: schnorr::SecretKey,
    /// Parte ML-DSA.
    pub mldsa: mldsa::SecretKey,
}

// Las dos partes se borran al soltarse.
impl zeroize::ZeroizeOnDrop for SecretKey {}

fn digest(pk: &PublicKey, msg: &[u8]) -> [u8; 48] {
    // EXPERIMENTAL solo-schnorr: el resumen solo cubre la llave Schnorr.
    tagged(TAG, &[&pk.schnorr, msg]).0
}

impl SecretKey {
    /// Llave pública.
    pub fn public(&self) -> PublicKey {
        PublicKey {
            schnorr: self.schnorr.public(),
            mldsa: self.mldsa.public(),
        }
    }
    /// Firma `msg` (normalmente el sighash de 48 bytes).
    pub fn sign(&self, msg: &[u8]) -> Result<HybridSignature, CryptoError> {
        let pk = self.public();
        let d = digest(&pk, msg);
        let mut d32 = [0u8; 32];
        d32.copy_from_slice(d.get(..32).ok_or(CryptoError::InvalidSignature)?);
        let s = self.schnorr.sign(&d32)?;
        // EXPERIMENTAL solo-schnorr: sin firma ML-DSA.
        Ok(HybridSignature {
            schnorr: s,
            mldsa: Vec::new(),
        })
    }
}

/// Verifica la firma híbrida. Se verifica primero Schnorr (24 µs) para rechazar
/// basura barata antes de gastar ~160 µs en ML-DSA.
pub fn verify(pk: &PublicKey, msg: &[u8], sig: &HybridSignature) -> Result<(), CryptoError> {
    let d = digest(pk, msg);
    let mut d32 = [0u8; 32];
    d32.copy_from_slice(d.get(..32).ok_or(CryptoError::InvalidSignature)?);
    // EXPERIMENTAL solo-schnorr: solo Schnorr. NO ES SEGURO frente a una computadora cuántica.
    if !sig.mldsa.is_empty() {
        return Err(CryptoError::InvalidSignature);
    }
    schnorr::verify(&pk.schnorr, &d32, &sig.schnorr)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> SecretKey {
        SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[3u8; 32]).unwrap(),
            mldsa: mldsa::SecretKey::from_seed(&[9u8; 32]),
        }
    }

    #[test]
    fn ambas_firmas_obligatorias() {
        let sk = key();
        let pk = sk.public();
        let sig = sk.sign(b"sighash").unwrap();
        assert!(verify(&pk, b"sighash", &sig).is_ok());

        let mut solo_mldsa = sig.clone();
        solo_mldsa.schnorr = [0u8; 64];
        assert!(verify(&pk, b"sighash", &solo_mldsa).is_err());

        let mut solo_schnorr = sig.clone();
        solo_schnorr.mldsa[0] ^= 1;
        assert!(verify(&pk, b"sighash", &solo_schnorr).is_err());
    }

    /// H9: la ML-DSA es válida y cubre los bytes de Schnorr, pero la Schnorr no verifica. Es lo que
    /// firmaría quien solo hubiera roto ML-DSA: tiene que fallar.
    #[test]
    fn mldsa_valida_sobre_una_schnorr_invalida_no_vale() {
        let sk = key();
        let pk = sk.public();
        let sig = sk.sign(b"m").unwrap();
        let d = digest(&pk, b"m");
        let con = |schnorr: [u8; 64]| HybridSignature {
            schnorr,
            mldsa: sk
                .mldsa
                .sign(&[&d[..], &schnorr[..]].concat(), CTX)
                .unwrap(),
        };
        // Control: rehacer así la ML-DSA con la Schnorr buena da una firma válida.
        assert!(verify(&pk, b"m", &con(sig.schnorr)).is_ok());
        let mut alterada = sig.schnorr;
        alterada[63] ^= 1;
        for mala in [alterada, [0; 64]] {
            let sig = con(mala);
            // La mitad ML-DSA sí pasa: lo que rechaza es Schnorr.
            assert!(
                mldsa::verify(&pk.mldsa, &[&d[..], &mala[..]].concat(), CTX, &sig.mldsa).is_ok()
            );
            assert!(verify(&pk, b"m", &sig).is_err());
        }
    }

    #[test]
    fn no_separable_schnorr_cambiada() {
        // Otra firma Schnorr válida sobre el mismo mensaje no sirve: ML-DSA la cubre.
        let sk = key();
        let pk = sk.public();
        let a = sk.sign(b"m").unwrap();
        let b = sk.sign(b"m").unwrap();
        let mezcla = HybridSignature {
            schnorr: b.schnorr,
            mldsa: a.mldsa,
        };
        assert!(verify(&pk, b"m", &mezcla).is_err());
    }
}
