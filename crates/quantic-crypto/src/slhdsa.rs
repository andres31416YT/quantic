//! SLH-DSA (FIPS 205), firma basada solo en hashes. Se usa en dos lugares:
//! * Hoja de recuperación: SHA2-256s (S6). SHA2-192s sigue siendo una versión de hoja válida.
//! * Segunda firma de los checkpoints (SHA2-256s, categoría 5).
//!
//! Su seguridad no depende de retículos: si ML-DSA cayera, sigue en pie.
use slh_dsa::{ParameterSet, Sha2_192s, Sha2_256s, Signature, SigningKey, VerifyingKey};

use crate::{CryptoError, rng};

/// Conjunto de parámetros admitido, identificado por un byte en la hoja.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Params {
    /// SLH-DSA-SHA2-192s: pk 48 B, firma 16 224 B, categoría 3.
    Sha2_192s,
    /// SLH-DSA-SHA2-256s: pk 64 B, firma 29 792 B, categoría 5.
    Sha2_256s,
}

impl Params {
    /// Byte que identifica el conjunto en hojas y checkpoints.
    pub fn id(self) -> u8 {
        match self {
            Params::Sha2_192s => 0x01,
            Params::Sha2_256s => 0x02,
        }
    }
    /// Desde el byte.
    pub fn from_id(b: u8) -> Option<Self> {
        match b {
            0x01 => Some(Params::Sha2_192s),
            0x02 => Some(Params::Sha2_256s),
            _ => None,
        }
    }
    /// Tamaño de la semilla `n`.
    pub fn n(self) -> usize {
        match self {
            Params::Sha2_192s => 24,
            Params::Sha2_256s => 32,
        }
    }
}

fn keygen<P: ParameterSet>(seed: &[u8; 96]) -> SigningKey<P> {
    let n = P::VkLen::USIZE / 2;
    let (sk_seed, rest) = seed.split_at(n);
    let (sk_prf, rest) = rest.split_at(n);
    let pk_seed = rest.get(..n).unwrap_or_default();
    SigningKey::<P>::slh_keygen_internal(sk_seed, sk_prf, pk_seed)
}

use slh_dsa::signature::Keypair;
use slh_dsa::signature::digest::typenum::Unsigned;

/// Llave pública desde 96 bytes de material (se usan los primeros 3·n).
pub fn public_from_seed(p: Params, seed: &[u8; 96]) -> Vec<u8> {
    match p {
        Params::Sha2_192s => keygen::<Sha2_192s>(seed).verifying_key().to_vec(),
        Params::Sha2_256s => keygen::<Sha2_256s>(seed).verifying_key().to_vec(),
    }
}

/// Firma (aleatorizada con `opt_rand` fresco).
pub fn sign(p: Params, seed: &[u8; 96], msg: &[u8], ctx: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let r = rng::array::<32>()?;
    let out = match p {
        Params::Sha2_192s => keygen::<Sha2_192s>(seed)
            .try_sign_with_context(msg, ctx, r.get(..24))
            .map(|s| s.to_vec()),
        Params::Sha2_256s => keygen::<Sha2_256s>(seed)
            .try_sign_with_context(msg, ctx, Some(&r))
            .map(|s| s.to_vec()),
    };
    out.map_err(|_| CryptoError::InvalidSignature)
}

fn verify_p<P: ParameterSet>(
    pk: &[u8],
    msg: &[u8],
    ctx: &[u8],
    sig: &[u8],
) -> Result<(), CryptoError> {
    let vk = VerifyingKey::<P>::try_from(pk).map_err(|_| CryptoError::InvalidKey)?;
    let sig = Signature::<P>::try_from(sig).map_err(|_| CryptoError::InvalidSignature)?;
    vk.try_verify_with_context(msg, ctx, &sig)
        .map_err(|_| CryptoError::InvalidSignature)
}

/// Verifica una firma SLH-DSA.
pub fn verify(p: Params, pk: &[u8], msg: &[u8], ctx: &[u8], sig: &[u8]) -> Result<(), CryptoError> {
    match p {
        Params::Sha2_192s => verify_p::<Sha2_192s>(pk, msg, ctx, sig),
        Params::Sha2_256s => verify_p::<Sha2_256s>(pk, msg, ctx, sig),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slh_192s_firma_y_verifica() {
        let seed = [5u8; 96];
        let pk = public_from_seed(Params::Sha2_192s, &seed);
        assert_eq!(pk.len(), 48);
        let sig = sign(Params::Sha2_192s, &seed, b"m", b"QTC-REC-v1").unwrap();
        assert_eq!(sig.len(), 16_224);
        assert!(verify(Params::Sha2_192s, &pk, b"m", b"QTC-REC-v1", &sig).is_ok());
        assert!(verify(Params::Sha2_192s, &pk, b"x", b"QTC-REC-v1", &sig).is_err());
    }
}
