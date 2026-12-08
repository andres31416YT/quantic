//! Armar y rearmar bloques compactos (M0-3).
//!
//! * [`build`]: la coinbase va siempre incluida; el resto, como id corto.
//! * [`Partial::new`]: llena cada id corto con la tx de la mempool que tenga ese id. Un id que
//!   aparece dos veces en el bloque hace imposible rearmarlo ([`Reconstruct::Collision`]): se
//!   pide el bloque completo. Si dos tx de la mempool comparten un id, ese lugar queda como
//!   faltante y se pide con `getblocktxn`.
//! * [`Partial::fill`]: completa con `blocktxn` y comprueba las raíces de Merkle antes de
//!   entregar el bloque a la cadena: si no coinciden fue un choque de ids (no una falta del
//!   par) y se pide el bloque completo.
use std::collections::HashMap;

use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_p2p::compact::{CompactBlock, ShortIdKey};
use quantic_primitives::{Block, Hash48, Transaction};

/// Arma el bloque compacto de `b` con la llave de `nonce`.
pub fn build(b: &Block, nonce: u64) -> CompactBlock {
    let key = ShortIdKey::new(&b.header, nonce);
    CompactBlock {
        header: b.header.clone(),
        aux_pow: b.aux_pow.clone(),
        nonce,
        short_ids: b
            .txs
            .iter()
            .skip(1)
            .map(|t| key.short_id(&ids::wtxid(t)))
            .collect(),
        prefilled: b.txs.first().map(|c| (0, c.clone())).into_iter().collect(),
    }
}

/// Resultado de rearmar.
#[derive(Debug)]
pub enum Reconstruct {
    /// Bloque completo, con las raíces de Merkle comprobadas.
    Done(Box<Block>),
    /// Faltan tx: pedir estos índices con `getblocktxn`.
    Missing(Box<Partial>, Vec<u32>),
    /// No se puede rearmar (ids repetidos o raíces que no coinciden): pedir completo el bloque
    /// con este id.
    Collision(Hash48),
}

/// Bloque a medio armar.
#[derive(Debug)]
pub struct Partial {
    cb: CompactBlock,
    slots: Vec<Option<Transaction>>,
}

impl Partial {
    /// Rearma `cb` con la mempool y las tx `extra` (huérfanas o recién rechazadas, por ejemplo).
    pub fn start(cb: CompactBlock, mp: &Mempool, extra: &[Transaction]) -> Reconstruct {
        let total = cb.tx_count();
        let mut slots: Vec<Option<Transaction>> = vec![None; total];
        for (i, tx) in &cb.prefilled {
            if let Some(s) = slots.get_mut(*i as usize) {
                *s = Some(tx.clone());
            }
        }
        // Lugar de cada id corto (los que no están incluidos, en orden).
        let key = ShortIdKey::new(&cb.header, cb.nonce);
        let mut want: HashMap<u64, usize> = HashMap::with_capacity(cb.short_ids.len());
        let mut free = (0..total).filter(|i| slots[*i].is_none());
        for sid in &cb.short_ids {
            let Some(pos) = free.next() else {
                return Reconstruct::Collision(ids::block_id(&cb.header));
            };
            if want.insert(*sid, pos).is_some() {
                return Reconstruct::Collision(ids::block_id(&cb.header));
            }
        }
        // Un id con dos candidatos distintos queda sin llenar.
        let mut clash: Vec<usize> = Vec::new();
        let extra: Vec<(&Transaction, Hash48)> = extra.iter().map(|t| (t, ids::wtxid(t))).collect();
        let candidates = mp.entries().map(|e| (&e.tx, e.wtxid)).chain(extra);
        let mut seen: HashMap<usize, Hash48> = HashMap::new();
        for (tx, w) in candidates {
            let Some(&pos) = want.get(&key.short_id(&w)) else {
                continue;
            };
            match seen.get(&pos) {
                Some(prev) if *prev != w => clash.push(pos),
                Some(_) => {}
                None => {
                    seen.insert(pos, w);
                    slots[pos] = Some(tx.clone());
                }
            }
        }
        for pos in clash {
            slots[pos] = None;
        }
        Self { cb, slots }.finish()
    }

    fn missing(&self) -> Vec<u32> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_none())
            .map(|(i, _)| i as u32)
            .collect()
    }

    fn finish(self) -> Reconstruct {
        let missing = self.missing();
        if !missing.is_empty() {
            return Reconstruct::Missing(Box::new(self), missing);
        }
        let b = Block {
            header: self.cb.header,
            aux_pow: self.cb.aux_pow,
            txs: self.slots.into_iter().flatten().collect(),
        };
        if ids::tx_merkle_root(&b) != b.header.merkle_root
            || ids::witness_merkle_root(&b) != b.header.witness_root
        {
            return Reconstruct::Collision(ids::block_id(&b.header));
        }
        Reconstruct::Done(Box::new(b))
    }

    /// Id del bloque.
    pub fn block_id(&self) -> Hash48 {
        ids::block_id(&self.cb.header)
    }

    /// Completa con las tx de `blocktxn`. `None`: no son tantas como las que faltaban (falta
    /// del par).
    pub fn fill(mut self, txs: Vec<Transaction>) -> Option<Reconstruct> {
        let missing = self.missing();
        if txs.len() != missing.len() {
            return None;
        }
        for (pos, tx) in missing.into_iter().zip(txs) {
            self.slots[pos as usize] = Some(tx);
        }
        Some(self.finish())
    }
}
