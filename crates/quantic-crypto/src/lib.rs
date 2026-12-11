//! Criptografía de Quantic. Único crate que toca primitivas criptográficas:
//! todo el resto del código llama a estas funciones y nunca a las librerías directamente.
//! Así un cambio de librería (o una segunda implementación para verificación doble)
//! se hace en un solo lugar.
#![forbid(unsafe_code)]

pub mod hash;
pub mod hybrid;
pub mod ids;
pub mod kdf;
pub mod kem;
pub mod mldsa;
pub mod rng;
pub mod schnorr;
pub mod slhdsa;
pub mod slip21;

#[cfg(test)]
mod kat;

use thiserror::Error;

/// Error criptográfico genérico. No da detalles a propósito (evita oráculos).
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CryptoError {
    /// Llave mal formada.
    #[error("llave inválida")]
    InvalidKey,
    /// Firma mal formada o que no verifica.
    #[error("firma inválida")]
    InvalidSignature,
    /// Texto cifrado o etiqueta inválidos.
    #[error("descifrado fallido")]
    Decrypt,
    /// Fuente de aleatoriedad del sistema no disponible.
    #[error("sin aleatoriedad del sistema")]
    Rng,
}
