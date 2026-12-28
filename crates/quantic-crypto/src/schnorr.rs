//! Schnorr BIP-340 sobre secp256k1. Aporta seguridad clásica probada durante la
//! transición; por sí sola **no** autoriza ningún gasto.
use k256::schnorr::{Signature, SigningKey, VerifyingKey};

use crate::{CryptoError, rng};

/// Tamaño de llave pública (x-only).
pub const PK_LEN: usize = 32;
/// Tamaño de firma.
pub const SIG_LEN: usize = 64;

/// Llave privada Schnorr.
pub struct SecretKey(SigningKey);

// `k256` borra el escalar al soltar `SigningKey`.
impl zeroize::ZeroizeOnDrop for SecretKey {}

impl SecretKey {
    /// Desde 32 bytes (en la cartera, derivados con SLIP-0021 y SLIP-0027; ADR 0007).
    pub fn from_bytes(b: &[u8; 32]) -> Result<Self, CryptoError> {
        SigningKey::from_slice(b)
            .map(Self)
            .map_err(|_| CryptoError::InvalidKey)
    }
    /// Llave pública x-only.
    pub fn public(&self) -> [u8; PK_LEN] {
        self.0.verifying_key().to_bytes().into()
    }
    /// Firma un resumen de 32 bytes con aleatoriedad auxiliar (BIP-340).
    pub fn sign(&self, msg32: &[u8; 32]) -> Result<[u8; SIG_LEN], CryptoError> {
        let aux = rng::array::<32>()?;
        let sig = self
            .0
            .sign_raw(msg32, &aux)
            .map_err(|_| CryptoError::InvalidSignature)?;
        Ok(sig.to_bytes())
    }
}

/// Verifica una firma BIP-340.
pub fn verify(pk: &[u8], msg32: &[u8; 32], sig: &[u8]) -> Result<(), CryptoError> {
    let vk = VerifyingKey::from_slice(pk).map_err(|_| CryptoError::InvalidKey)?;
    let sig = Signature::from_slice(sig).map_err(|_| CryptoError::InvalidSignature)?;
    vk.verify_raw(msg32, &sig)
        .map_err(|_| CryptoError::InvalidSignature)
}
