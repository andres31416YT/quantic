//! Intercambio de llaves híbrido para el transporte P2P: X25519 + ML-KEM-1024.
//!
//! Combinador al estilo X-Wing (draft-connolly-cfrg-xwing-kem) pero con ML-KEM-1024
//! (categoría 5), como decidió la evaluación v2:
//! `ss = SHA3-256( "QTC-KEM-v1" ‖ ss_mlkem ‖ ss_x25519 ‖ ct_x25519 ‖ pk_x25519 )`.
//! El secreto es seguro mientras **uno** de los dos esquemas lo sea.
use ml_kem::{
    B32, Ciphertext, Decapsulate, DecapsulationKey, EncapsulationKey, KeyExport, MlKem1024, Seed,
    TryKeyInit,
};
use sha3::{Digest, Sha3_256};
use x25519_dalek::{PublicKey as XPublic, StaticSecret};
use zeroize::Zeroizing;

use crate::{CryptoError, rng};

/// Bytes de la llave de encapsulación ML-KEM-1024.
pub const MLKEM_EK_LEN: usize = 1568;
/// Bytes del texto cifrado ML-KEM-1024.
pub const MLKEM_CT_LEN: usize = 1568;
/// Mensaje 1 (iniciador → receptor): ek ML-KEM ‖ pk X25519.
pub const MSG1_LEN: usize = MLKEM_EK_LEN + 32;
/// Mensaje 2 (receptor → iniciador): ct ML-KEM ‖ pk X25519 efímera.
pub const MSG2_LEN: usize = MLKEM_CT_LEN + 32;

/// Secreto compartido de 32 bytes (se borra al soltarse).
pub type SharedSecret = Zeroizing<[u8; 32]>;

fn combine(ss_k: &[u8], ss_x: &[u8], ct_x: &[u8], pk_x: &[u8]) -> SharedSecret {
    let mut h = Sha3_256::new();
    h.update(b"QTC-KEM-v1");
    h.update(ss_k);
    h.update(ss_x);
    h.update(ct_x);
    h.update(pk_x);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&h.finalize());
    out
}

/// Llave de decapsulación desde la semilla `d ‖ z` de 64 bytes (FIPS 203, ML-KEM.KeyGen_internal).
pub(crate) fn dk_from_seed(seed: &[u8; 64]) -> DecapsulationKey<MlKem1024> {
    DecapsulationKey::<MlKem1024>::from_seed(Seed::from(*seed))
}

/// Encapsula con la aleatoriedad `m` dada. La llave se comprueba antes: `new_from_slice` aplica
/// la comprobación de módulo de FIPS 203 §7.2. Fuera de las pruebas, `m` es aleatorio.
pub(crate) fn encapsulate(
    ek: &[u8],
    m: &[u8; 32],
) -> Result<(Vec<u8>, Zeroizing<[u8; 32]>), CryptoError> {
    let ek =
        EncapsulationKey::<MlKem1024>::new_from_slice(ek).map_err(|_| CryptoError::InvalidKey)?;
    let m: B32 = (*m).into();
    let (ct, ss) = ek.encapsulate_deterministic(&m);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&ss);
    Ok((ct.to_vec(), out))
}

/// Decapsula (con rechazo implícito: un texto cifrado alterado da un secreto pseudoaleatorio,
/// no un error). Solo falla si el largo no es el de ML-KEM-1024.
pub(crate) fn decapsulate(
    dk: &DecapsulationKey<MlKem1024>,
    ct: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let ct = Ciphertext::<MlKem1024>::try_from(ct).map_err(|_| CryptoError::Decrypt)?;
    let ss = dk.decapsulate(&ct);
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&ss);
    Ok(out)
}

/// Estado del iniciador entre el mensaje 1 y el 2.
pub struct Initiator {
    dk: DecapsulationKey<MlKem1024>,
    x_sk: StaticSecret,
    x_pk: XPublic,
}

impl Initiator {
    /// Genera llaves efímeras y el mensaje 1.
    pub fn start() -> Result<(Self, Vec<u8>), CryptoError> {
        let seed = Zeroizing::new(rng::array::<64>()?);
        let dk = dk_from_seed(&seed);
        let x_sk = StaticSecret::from(rng::array::<32>()?);
        let x_pk = XPublic::from(&x_sk);
        let mut msg = dk.encapsulation_key().to_bytes().to_vec();
        msg.extend_from_slice(x_pk.as_bytes());
        Ok((Self { dk, x_sk, x_pk }, msg))
    }

    /// Procesa el mensaje 2 y devuelve el secreto compartido.
    pub fn finish(self, msg2: &[u8]) -> Result<SharedSecret, CryptoError> {
        if msg2.len() != MSG2_LEN {
            return Err(CryptoError::Decrypt);
        }
        let (ct, xr) = msg2.split_at(MLKEM_CT_LEN);
        let ss_k = decapsulate(&self.dk, ct)?;
        let xr: [u8; 32] = xr.try_into().map_err(|_| CryptoError::Decrypt)?;
        let ss_x = self.x_sk.diffie_hellman(&XPublic::from(xr));
        if !ss_x.was_contributory() {
            return Err(CryptoError::InvalidKey);
        }
        Ok(combine(
            &ss_k[..],
            ss_x.as_bytes(),
            &xr,
            self.x_pk.as_bytes(),
        ))
    }
}

/// Lado receptor: procesa el mensaje 1, devuelve (mensaje 2, secreto).
pub fn respond(msg1: &[u8]) -> Result<(Vec<u8>, SharedSecret), CryptoError> {
    if msg1.len() != MSG1_LEN {
        return Err(CryptoError::InvalidKey);
    }
    let (ek, xi) = msg1.split_at(MLKEM_EK_LEN);
    let (ct, ss_k) = encapsulate(ek, &rng::array::<32>()?)?;
    let xi: [u8; 32] = xi.try_into().map_err(|_| CryptoError::InvalidKey)?;
    let x_sk = StaticSecret::from(rng::array::<32>()?);
    let x_pk = XPublic::from(&x_sk);
    let ss_x = x_sk.diffie_hellman(&XPublic::from(xi));
    if !ss_x.was_contributory() {
        return Err(CryptoError::InvalidKey);
    }
    let ss = combine(&ss_k[..], ss_x.as_bytes(), x_pk.as_bytes(), &xi);
    let mut msg2 = ct.to_vec();
    msg2.extend_from_slice(x_pk.as_bytes());
    Ok((msg2, ss))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambos_lados_obtienen_el_mismo_secreto() {
        let (ini, m1) = Initiator::start().unwrap();
        assert_eq!(m1.len(), MSG1_LEN);
        let (m2, ss_r) = respond(&m1).unwrap();
        assert_eq!(m2.len(), MSG2_LEN);
        let ss_i = ini.finish(&m2).unwrap();
        assert_eq!(*ss_i, *ss_r);
    }
}
