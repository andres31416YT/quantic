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
use quantic_primitives::Hash48;

use crate::params::ChainParams;

/// Contexto FIPS 204/205 de las firmas de checkpoint.
pub const CTX: &[u8] = b"QTC-CKP-v1";

/// Firma de un custodio.
#[derive(Clone, Debug)]
pub struct CheckpointSig {
    /// Índice del custodio en `ChainParams::checkpoint_signers`.
    pub signer: u8,
    /// Firma ML-DSA-87.
    pub mldsa: Vec<u8>,
    /// Firma SLH-DSA-SHA2-256s.
    pub slh: Vec<u8>,
}

/// Checkpoint.
#[derive(Clone, Debug)]
pub struct Checkpoint {
    /// Altura.
    pub height: u64,
    /// Id del bloque.
    pub block_id: Hash48,
    /// Firmas.
    pub sigs: Vec<CheckpointSig>,
}

/// Mensaje firmado (incluye la red para que no se reutilice entre redes).
pub fn message(p: &ChainParams, height: u64, id: &Hash48) -> Hash48 {
    tagged(tags::CHECKPOINT, &[&p.magic, &height.to_le_bytes(), &id.0])
}

/// ¿Tiene el checkpoint al menos `threshold` custodios distintos con ambas firmas válidas?
pub fn verify(cp: &Checkpoint, p: &ChainParams) -> bool {
    if p.checkpoint_threshold == 0 {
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
