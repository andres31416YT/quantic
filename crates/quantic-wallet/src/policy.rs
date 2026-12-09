//! Políticas de la cartera: confirmaciones según monto y constructores de la hoja de política
//! (0x03: multifirma, HTLC, canal).
//!
//! Confirmaciones según monto (evaluación v2: 7 por defecto; con 30 % del hashrate el
//! éxito de un doble gasto es 0,067 % con las defensas activas).
//! Los umbrales están en quanta y son configurables por el comerciante.

use quantic_crypto::{CryptoError, hybrid};
use quantic_primitives::{Hash48, Transaction, TxOut, Witness};
use quantic_script::{
    Leaf,
    leaf::{HashKind, PolicyLeaf, policy_key_hash, standard_commitment},
    sighash::sighash,
};

/// Umbrales (quanta) que separan pagos chicos, medianos y grandes.
#[derive(Clone, Copy, Debug)]
pub struct ConfirmationPolicy {
    /// Hasta este monto: `small_confs`.
    pub medium_from: u64,
    /// Desde este monto: `large_confs`.
    pub large_from: u64,
}

impl Default for ConfirmationPolicy {
    fn default() -> Self {
        // S13: valores por defecto (100 QTIC y 10 000 QTIC); el comerciante puede subirlos,
        // nunca bajar de 7 confirmaciones.
        Self {
            medium_from: 100 * 100_000_000,
            large_from: 10_000 * 100_000_000,
        }
    }
}

impl ConfirmationPolicy {
    /// Confirmaciones exigidas para considerar firme un pago de `amount`.
    /// Nunca baja de 7, aunque el estudio de defensas consideraba 6 para montos chicos.
    pub fn required(&self, amount: u64) -> u32 {
        if amount >= self.large_from {
            21
        } else if amount >= self.medium_from {
            12
        } else {
            7
        }
    }
}

// ---------------------------------------------------------------- hoja de política (0x03)
//
// Constructores de la hoja 0x03 y firma parcial: cada firmante produce su `firma_i` con
// [`sign_part`] y un combinador arma el testigo con [`combine`].

/// Hoja k-de-n sin bloqueos ni hashlock. `None` si `k`/`n` están fuera de rango o hay llaves
/// repetidas.
pub fn multisig(k: u8, keys: &[hybrid::PublicKey]) -> Option<PolicyLeaf> {
    checked(PolicyLeaf {
        k,
        keys: keys.iter().map(policy_key_hash).collect(),
        after: None,
        older: None,
        hashlock: None,
    })
}

/// Las dos hojas de un HTLC: `{ receptor Y hashlock }` O `{ emisor Y after(timeout) }`.
pub fn htlc(
    receiver: &hybrid::PublicKey,
    sender: &hybrid::PublicKey,
    hash: (HashKind, [u8; 32]),
    timeout: u32,
) -> Option<(PolicyLeaf, PolicyLeaf)> {
    let claim = PolicyLeaf {
        hashlock: Some(hash),
        ..multisig(1, std::slice::from_ref(receiver))?
    };
    let refund = PolicyLeaf {
        after: Some(timeout),
        ..multisig(1, std::slice::from_ref(sender))?
    };
    Some((checked(claim)?, checked(refund)?))
}

/// Las dos hojas de la salida "para el que cierra" de un canal (ver `docs/l2.md`):
/// `{ el que cierra Y older(to_self_delay) }` O `{ el otro Y hashlock(secreto de revocación) }`.
/// `to_self_delay` va en bloques.
pub fn channel_to_self(
    owner: &hybrid::PublicKey,
    other: &hybrid::PublicKey,
    to_self_delay: u16,
    revocation_hash: [u8; 32],
) -> Option<(PolicyLeaf, PolicyLeaf)> {
    let delayed = PolicyLeaf {
        older: Some(u32::from(to_self_delay)),
        ..multisig(1, std::slice::from_ref(owner))?
    };
    let revoked = PolicyLeaf {
        hashlock: Some((HashKind::Sha3_256, revocation_hash)),
        ..multisig(1, std::slice::from_ref(other))?
    };
    Some((checked(delayed)?, checked(revoked)?))
}

/// Árbol de dos hojas: (raíz, prueba de `a`, prueba de `b`).
pub fn tree2(a: &PolicyLeaf, b: &PolicyLeaf) -> (Hash48, Vec<Hash48>, Vec<Hash48>) {
    standard_commitment(&Leaf::Policy(a.clone()), &Leaf::Policy(b.clone()))
}

/// Firma parcial de un firmante: `schnorr_pk ‖ mldsa_pk ‖ σ_schnorr ‖ σ_mldsa`, sobre el sighash
/// de la entrada `index` con esta hoja.
pub fn sign_part(
    tx: &Transaction,
    index: usize,
    spent: &[TxOut],
    leaf: &PolicyLeaf,
    key: &hybrid::SecretKey,
) -> Result<Vec<u8>, CryptoError> {
    let idx = u32::try_from(index).map_err(|_| CryptoError::InvalidSignature)?;
    let lh = Leaf::Policy(leaf.clone()).hash();
    let sig = key.sign(&sighash(tx, idx, spent, &lh).0)?;
    let pk = key.public();
    Ok([&pk.schnorr[..], &pk.mldsa, &sig.schnorr, &sig.mldsa].concat())
}

/// Arma el testigo `[hoja, prueba, preimagen_o_vacío, selector, firma_1 … firma_k]` con las
/// firmas parciales `(índice del firmante, firma_i)`. Usa las `k` de índice más bajo si sobran.
/// `None` si faltan firmas o hay un índice fuera de rango.
pub fn combine(
    leaf: &PolicyLeaf,
    path: &[Hash48],
    preimage: Option<[u8; 32]>,
    parts: &[(usize, Vec<u8>)],
) -> Option<Witness> {
    let mut parts: Vec<&(usize, Vec<u8>)> = parts.iter().collect();
    parts.sort_by_key(|(i, _)| *i);
    parts.dedup_by_key(|(i, _)| *i);
    let k = usize::from(leaf.k);
    if parts.len() < k || parts.iter().any(|(i, _)| *i >= leaf.keys.len()) {
        return None;
    }
    parts.truncate(k);
    let selector: u16 = parts.iter().fold(0, |s, (i, _)| s | (1 << i));
    let mut items = vec![
        Leaf::Policy(leaf.clone()).encode(),
        path.iter().flat_map(|h| h.0).collect(),
        preimage.map(Vec::from).unwrap_or_default(),
        selector.to_le_bytes().to_vec(),
    ];
    items.extend(parts.into_iter().map(|(_, s)| s.clone()));
    Some(Witness(items))
}

/// La hoja, si cumple las reglas de forma.
fn checked(p: PolicyLeaf) -> Option<PolicyLeaf> {
    p.is_valid().then_some(p)
}
