//! Aleatoriedad del sistema operativo. Si falla, se aborta la operación (nunca se usa un
//! generador de respaldo débil).
use crate::CryptoError;

/// Llena `buf` con bytes del CSPRNG del sistema.
pub fn fill(buf: &mut [u8]) -> Result<(), CryptoError> {
    getrandom::fill(buf).map_err(|_| CryptoError::Rng)
}

/// Devuelve un arreglo aleatorio.
pub fn array<const N: usize>() -> Result<[u8; N], CryptoError> {
    let mut b = [0u8; N];
    fill(&mut b)?;
    Ok(b)
}
