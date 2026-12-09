//! Checkpoints firmados: 5 de 7 custodios, cada uno con ML-DSA-87 **y** SLH-DSA-SHA2-256s.
//!
//! * Un checkpoint fija `(altura, id)`. Toda cadena que no contenga ese bloque es inválida.
//! * Caduca a las 262 800 alturas (~1 año): no puede congelar la cadena para siempre.
//! * Regla de retiro (evaluación v2): se dejan de emitir solo cuando la minería fusionada
//!   supera 30 % del hashrate de BTC y ningún pool pasa de 40 %, con prórrogas trimestrales
//!   y un máximo de 3 años. Esa regla es de gobernanza y vive en `docs/`, no en el código.
use std::collections::BTreeSet;

use quantic_crypto::{
    hash::{tagged, tags},
    mldsa, slhdsa,
};
use quantic_primitives::{
    Decodable, DecodeError, Encodable, Hash48,
    encode::{Reader, write_varint},
};

use crate::params::ChainParams;

/// Contexto FIPS 204/205 de las firmas de checkpoint.
pub const CTX: &[u8] = b"QTC-CKP-v1";
/// Largo de una firma SLH-DSA-SHA2-256s.
pub const SLH_SIG_LEN: usize = 29_792;
/// Firmas como máximo en un checkpoint (hay 7 custodios; margen para una rotación).
pub const MAX_SIGS: usize = 16;

/// Firma de un custodio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckpointSig {
    /// Índice del custodio en `ChainParams::checkpoint_signers`.
    pub signer: u8,
    /// Firma ML-DSA-87.
    pub mldsa: Vec<u8>,
    /// Firma SLH-DSA-SHA2-256s.
    pub slh: Vec<u8>,
}

/// Checkpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    /// Altura.
    pub height: u64,
    /// Id del bloque.
    pub block_id: Hash48,
    /// Firmas.
    pub sigs: Vec<CheckpointSig>,
}

impl Encodable for CheckpointSig {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.signer);
        out.extend_from_slice(&self.mldsa);
        out.extend_from_slice(&self.slh);
    }
}

impl Decodable for CheckpointSig {
    /// Largos fijos: índice (1 B) ‖ ML-DSA-87 (4.627 B) ‖ SLH-DSA-SHA2-256s (29.792 B).
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            signer: u8::decode(r)?,
            mldsa: r.take(quantic_crypto::mldsa::SIG_LEN)?.to_vec(),
            slh: r.take(SLH_SIG_LEN)?.to_vec(),
        })
    }
}

impl Encodable for Checkpoint {
    fn encode(&self, out: &mut Vec<u8>) {
        self.height.encode(out);
        self.block_id.encode(out);
        write_varint(out, self.sigs.len() as u64);
        for s in &self.sigs {
            s.encode(out);
        }
    }
}

impl Decodable for Checkpoint {
    /// Como mucho [`MAX_SIGS`] firmas, con índices de custodio estrictamente crecientes (sin
    /// repetidos: cada uno cuenta una vez).
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let height = u64::decode(r)?;
        let block_id = Hash48::decode(r)?;
        let n = r.len_prefix(MAX_SIGS as u64)?;
        let mut sigs: Vec<CheckpointSig> = Vec::with_capacity(n);
        for _ in 0..n {
            let s = CheckpointSig::decode(r)?;
            if sigs.last().is_some_and(|l| l.signer >= s.signer) {
                return Err(DecodeError::Invalid("custodios desordenados o repetidos"));
            }
            sigs.push(s);
        }
        Ok(Self {
            height,
            block_id,
            sigs,
        })
    }
}

/// Mensaje firmado (incluye la red para que no se reutilice entre redes).
pub fn message(p: &ChainParams, height: u64, id: &Hash48) -> Hash48 {
    tagged(tags::CHECKPOINT, &[&p.magic, &height.to_le_bytes(), &id.0])
}

/// Firma de un custodio con sus semillas (ML-DSA-87: 32 B; SLH-DSA-SHA2-256s: 96 B). Para la
/// herramienta de los custodios (`quantic-ckp`), que corre sin conexión.
pub fn sign(
    p: &ChainParams,
    height: u64,
    id: &Hash48,
    signer: u8,
    mldsa_seed: &[u8; 32],
    slh_seed: &[u8; 96],
) -> Result<CheckpointSig, quantic_crypto::CryptoError> {
    let msg = message(p, height, id);
    Ok(CheckpointSig {
        signer,
        mldsa: mldsa::SecretKey::from_seed(mldsa_seed).sign(&msg.0, CTX)?,
        slh: slhdsa::sign(slhdsa::Params::Sha2_256s, slh_seed, &msg.0, CTX)?,
    })
}

/// ¿Alcanzaría el umbral si todas las firmas fueran válidas? Comprobación barata (sin
/// verificar nada) para descartar basura antes de gastar CPU en las firmas.
pub fn plausible(cp: &Checkpoint, p: &ChainParams) -> bool {
    p.checkpoint_threshold > 0
        && cp
            .sigs
            .iter()
            .filter(|s| (s.signer as usize) < p.checkpoint_signers.len())
            .count()
            >= p.checkpoint_threshold
}

/// ¿Tiene el checkpoint al menos `threshold` custodios distintos con ambas firmas válidas?
pub fn verify(cp: &Checkpoint, p: &ChainParams) -> bool {
    if !plausible(cp, p) {
        return false;
    }
    let msg = message(p, cp.height, &cp.block_id);
    let mut ok = BTreeSet::new();
    for s in &cp.sigs {
        let Some(k) = p.checkpoint_signers.get(s.signer as usize) else {
            continue;
        };
        let m = mldsa::verify(&k.mldsa_pk, &msg.0, CTX, &s.mldsa).is_ok();
        let h = slhdsa::verify(slhdsa::Params::Sha2_256s, &k.slh_pk, &msg.0, CTX, &s.slh).is_ok();
        if m && h {
            ok.insert(s.signer);
        }
    }
    ok.len() >= p.checkpoint_threshold
}

/// ¿Sigue vigente a la altura `tip`?
pub fn is_active(cp: &Checkpoint, tip: u64, p: &ChainParams) -> bool {
    tip >= cp.height && tip < cp.height.saturating_add(p.checkpoint_validity)
}
