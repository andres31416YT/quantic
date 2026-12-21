//! ML-DSA-87 (FIPS 204, categoría NIST 5).
//!
//! Firma "hedged": usa aleatoriedad fresca **y** la llave, así un RNG defectuoso no filtra
//! la llave y un ataque de fallos sobre la firma determinista no aplica.
//!
//! Verificación doble (`feature = "dual-verify"`, activa en `quanticd` de producción):
//! la firma debe ser aceptada por dos implementaciones independientes. En 2026 se publicaron
//! fallos de verificación en `ml-dsa` (CVE-2026-24850) y en `libcrux-ml-dsa`
//! (RUSTSEC-2026-0125) que aceptaban firmas inválidas; exigir ambas cierra esa clase de error.
use ml_dsa::{EncodedVerifyingKey, MlDsa87, Signature, SigningKey, VerifyingKey};

use crate::{CryptoError, rng};

/// Llave pública ML-DSA-87.
pub const PK_LEN: usize = 2592;
/// Firma ML-DSA-87.
pub const SIG_LEN: usize = 4627;

/// Llave privada; se guarda solo la semilla de 32 bytes (se borra de memoria al soltarse).
pub struct SecretKey(SigningKey<MlDsa87>);

// `ml-dsa` con `zeroize` borra la semilla y la llave expandida al soltar `SigningKey`.
impl zeroize::ZeroizeOnDrop for SecretKey {}

impl SecretKey {
    /// Desde la semilla ξ de 32 bytes (FIPS 204, ML-DSA.KeyGen_internal).
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_seed(&(*seed).into()))
    }
    /// Llave pública codificada.
    pub fn public(&self) -> Vec<u8> {
        self.0.expanded_key().verifying_key().encode().to_vec()
    }
    /// Firma `msg` con contexto `ctx` (≤ 255 bytes), FIPS 204 Algoritmo 2, modo hedged.
    pub fn sign(&self, msg: &[u8], ctx: &[u8]) -> Result<Vec<u8>, CryptoError> {
        self.sign_with_rnd(msg, ctx, &rng::array::<32>()?)
    }

    /// Firma con `rnd` dado (todo ceros = la variante determinista de FIPS 204). Solo la usan
    /// `sign` y los vectores de prueba: fuera de ellos `rnd` tiene que ser aleatorio.
    pub(crate) fn sign_with_rnd(
        &self,
        msg: &[u8],
        ctx: &[u8],
        rnd: &[u8; 32],
    ) -> Result<Vec<u8>, CryptoError> {
        let ctx_len = u8::try_from(ctx.len()).map_err(|_| CryptoError::InvalidSignature)?;
        let sig = self
            .0
            .expanded_key()
            .sign_internal(&[&[0, ctx_len], ctx, msg], &(*rnd).into());
        Ok(sig.encode().to_vec())
    }
}

/// Verifica con la implementación principal (RustCrypto).
pub(crate) fn verify_primary(
    pk: &[u8],
    msg: &[u8],
    ctx: &[u8],
    sig: &[u8],
) -> Result<(), CryptoError> {
    let enc = EncodedVerifyingKey::<MlDsa87>::try_from(pk).map_err(|_| CryptoError::InvalidKey)?;
    let vk = VerifyingKey::<MlDsa87>::decode(&enc);
    // Codificación canónica: re-codificar debe dar los mismos bytes.
    if vk.encode().as_slice() != pk {
        return Err(CryptoError::InvalidKey);
    }
    let sig = Signature::<MlDsa87>::try_from(sig).map_err(|_| CryptoError::InvalidSignature)?;
    if vk.verify_with_context(msg, ctx, &sig) {
        Ok(())
    } else {
        Err(CryptoError::InvalidSignature)
    }
}

/// Segunda implementación independiente: `libcrux-ml-dsa` (Cryspen, verificada formalmente
/// con hax/F*; >= 0.0.9 corrige RUSTSEC-2026-0125). Ver ADR-0003.
#[cfg(feature = "dual-verify")]
pub(crate) fn verify_secondary(
    pk: &[u8],
    msg: &[u8],
    ctx: &[u8],
    sig: &[u8],
) -> Result<(), CryptoError> {
    use libcrux_ml_dsa::ml_dsa_87::{MLDSA87Signature, MLDSA87VerificationKey, verify};
    // Doble de prueba: no se compila fuera de `cargo test`, y solo puede rechazar.
    #[cfg(test)]
    if tests::LIBCRUX_RECHAZA.get() {
        return Err(CryptoError::InvalidSignature);
    }
    let pk: [u8; PK_LEN] = pk.try_into().map_err(|_| CryptoError::InvalidKey)?;
    let sig: [u8; SIG_LEN] = sig.try_into().map_err(|_| CryptoError::InvalidSignature)?;
    verify(
        &MLDSA87VerificationKey::new(pk),
        msg,
        ctx,
        &MLDSA87Signature::new(sig),
    )
    .map_err(|_| CryptoError::InvalidSignature)
}

/// Veredicto de cada implementación por separado: `(RustCrypto, libcrux)`. Solo para las
/// pruebas diferenciales y el fuzzing; para validar se usa [`verify`].
#[cfg(feature = "dual-verify")]
#[doc(hidden)]
pub fn verify_each(pk: &[u8], msg: &[u8], ctx: &[u8], sig: &[u8]) -> (bool, bool) {
    if pk.len() != PK_LEN || sig.len() != SIG_LEN {
        return (false, false);
    }
    (
        verify_primary(pk, msg, ctx, sig).is_ok(),
        verify_secondary(pk, msg, ctx, sig).is_ok(),
    )
}

/// Verifica una firma ML-DSA-87. Con `dual-verify`, ambas implementaciones deben aceptar.
pub fn verify(pk: &[u8], msg: &[u8], ctx: &[u8], sig: &[u8]) -> Result<(), CryptoError> {
    if pk.len() != PK_LEN || sig.len() != SIG_LEN {
        return Err(CryptoError::InvalidSignature);
    }
    verify_primary(pk, msg, ctx, sig)?;
    #[cfg(feature = "dual-verify")]
    verify_secondary(pk, msg, ctx, sig)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "dual-verify")]
    thread_local! {
        /// Hace que `verify_secondary` rechace todo en este hilo.
        pub(super) static LIBCRUX_RECHAZA: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Basta con que rechace una de las dos librerías. No se conoce una firma en la que no
    /// coincidan, así que se hace fallar a la segunda a propósito.
    #[cfg(feature = "dual-verify")]
    #[test]
    fn si_solo_una_libreria_acepta_no_vale() {
        let sk = SecretKey::from_seed(&[7u8; 32]);
        let pk = sk.public();
        let sig = sk.sign(b"hola", b"QTC").unwrap();
        assert_eq!(verify(&pk, b"hola", b"QTC", &sig), Ok(()));
        LIBCRUX_RECHAZA.set(true);
        assert_eq!(verify_each(&pk, b"hola", b"QTC", &sig), (true, false));
        let r = verify(&pk, b"hola", b"QTC", &sig);
        LIBCRUX_RECHAZA.set(false);
        assert_eq!(r, Err(CryptoError::InvalidSignature));
    }

    #[test]
    fn firma_y_verifica() {
        let sk = SecretKey::from_seed(&[7u8; 32]);
        let pk = sk.public();
        assert_eq!(pk.len(), PK_LEN);
        let sig = sk.sign(b"hola", b"QTC").unwrap();
        assert_eq!(sig.len(), SIG_LEN);
        assert!(verify(&pk, b"hola", b"QTC", &sig).is_ok());
        assert!(verify(&pk, b"hola", b"OTRO", &sig).is_err());
        let mut bad = sig.clone();
        bad[100] ^= 1;
        assert!(verify(&pk, b"hola", b"QTC", &bad).is_err());
    }
}
