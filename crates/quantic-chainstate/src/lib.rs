//! Estado de la cadena: UTXO persistente, aplicar y deshacer bloques, índice de commits.
//!
//! Regla de oro: el estado solo cambia en [`ChainState::apply_block`] y
//! [`ChainState::undo_block`], cada uno en **un** lote atómico de almacenamiento.
#![forbid(unsafe_code)]

pub mod chain;
pub mod index;

pub use chain::{Chain, ChainError};

use std::sync::Arc;

use quantic_consensus::{
    UtxoView,
    commit_reveal::CommitIndex,
    validation::{Coin, ConnectSummary},
};
use quantic_crypto::ids;
use quantic_primitives::{
    Amount, Block, Decodable, Encodable, Hash48, OutPoint, TxOut,
    encode::{DecodeError, Reader},
};
use quantic_storage::{Column, KvStore, Op, StorageError};
use thiserror::Error;

/// Errores.
#[derive(Debug, Error)]
pub enum ChainStateError {
    /// Almacenamiento.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// Datos corruptos en disco.
    #[error("datos corruptos: {0}")]
    Corrupt(#[from] DecodeError),
}

fn key(op: &OutPoint) -> Vec<u8> {
    op.to_bytes()
}

fn encode_coin(c: &Coin) -> Vec<u8> {
    let mut v = Vec::new();
    c.out.encode(&mut v);
    c.height.encode(&mut v);
    v.push(u8::from(c.coinbase));
    v
}

fn decode_coin(b: &[u8]) -> Result<Coin, DecodeError> {
    let mut r = Reader::new(b);
    let out = TxOut::decode(&mut r)?;
    let height = u64::decode(&mut r)?;
    let coinbase = u8::decode(&mut r)? == 1;
    Ok(Coin {
        out,
        height,
        coinbase,
    })
}

/// Estado de la cadena sobre un [`KvStore`].
pub struct ChainState {
    store: Arc<dyn KvStore>,
}

impl ChainState {
    /// Nuevo estado.
    pub fn new(store: Arc<dyn KvStore>) -> Self {
        Self { store }
    }

    /// Punta aplicada: (id, altura). `None` si todavía no se aplicó ningún bloque.
    pub fn tip(&self) -> Result<Option<(Hash48, u64)>, ChainStateError> {
        let Some(b) = self.store.get(Column::Meta, b"tip")? else {
            return Ok(None);
        };
        let mut r = Reader::new(&b);
        let id = Hash48::decode(&mut r)?;
        let h = u64::from_le_bytes(r.array()?);
        Ok(Some((id, h)))
    }

    /// Fija el génesis como punta (no toca el UTXO: su coinbase no se puede gastar).
    pub fn set_genesis(&self, id: &Hash48) -> Result<(), ChainStateError> {
        self.store.write(vec![Op::Put(
            Column::Meta,
            b"tip".to_vec(),
            [id.0.as_slice(), &0u64.to_le_bytes()].concat(),
        )])?;
        Ok(())
    }

    /// Altura de la punta (0 sin bloques).
    pub fn tip_height(&self) -> u64 {
        self.tip().ok().flatten().map_or(0, |(_, h)| h)
    }

    /// Aplica un bloque ya validado por `connect_block`.
    pub fn apply_block(
        &self,
        b: &Block,
        height: u64,
        s: &ConnectSummary,
    ) -> Result<(), ChainStateError> {
        let mut batch = Vec::new();
        let mut undo = Vec::new();
        for (op, coin) in &s.spent {
            batch.push(Op::Delete(Column::Utxo, key(op)));
            op.encode(&mut undo);
            undo.extend_from_slice(&encode_coin(coin));
        }
        for (ti, tx) in b.txs.iter().enumerate() {
            let txid = ids::txid(tx);
            for (vout, o) in tx.outputs.iter().enumerate() {
                let op = OutPoint {
                    txid,
                    vout: vout as u32,
                };
                if o.value == Amount::ZERO {
                    // Salida de valor 0 = commit de commit-reveal: no entra al UTXO.
                    batch.push(Op::Put(
                        Column::Commits,
                        o.commitment.0.to_vec(),
                        height.to_le_bytes().to_vec(),
                    ));
                    continue;
                }
                let coin = Coin {
                    out: o.clone(),
                    height,
                    coinbase: ti == 0,
                };
                batch.push(Op::Put(Column::Utxo, key(&op), encode_coin(&coin)));
            }
        }
        let id = ids::block_id(&b.header);
        batch.push(Op::Put(Column::Undo, id.0.to_vec(), undo));
        batch.push(Op::Put(
            Column::Meta,
            b"tip".to_vec(),
            [id.0.as_slice(), &height.to_le_bytes()].concat(),
        ));
        self.store.write(batch)?;
        Ok(())
    }

    /// Deshace el bloque de la punta (reorganización ≤ 20 bloques).
    pub fn undo_block(&self, b: &Block, prev_tip: (Hash48, u64)) -> Result<(), ChainStateError> {
        let id = ids::block_id(&b.header);
        let mut batch = Vec::new();
        for tx in &b.txs {
            let txid = ids::txid(tx);
            for (vout, o) in tx.outputs.iter().enumerate() {
                if o.value == Amount::ZERO {
                    batch.push(Op::Delete(Column::Commits, o.commitment.0.to_vec()));
                } else {
                    batch.push(Op::Delete(
                        Column::Utxo,
                        key(&OutPoint {
                            txid,
                            vout: vout as u32,
                        }),
                    ));
                }
            }
        }
        let undo = self.store.get(Column::Undo, &id.0)?.unwrap_or_default();
        let mut r = Reader::new(&undo);
        while !r.is_empty() {
            let op = OutPoint::decode(&mut r)?;
            let out = TxOut::decode(&mut r)?;
            let height = u64::decode(&mut r)?;
            let cb = u8::decode(&mut r)? == 1;
            batch.push(Op::Put(
                Column::Utxo,
                key(&op),
                encode_coin(&Coin {
                    out,
                    height,
                    coinbase: cb,
                }),
            ));
        }
        batch.push(Op::Delete(Column::Undo, id.0.to_vec()));
        batch.push(Op::Put(
            Column::Meta,
            b"tip".to_vec(),
            [prev_tip.0.0.as_slice(), &prev_tip.1.to_le_bytes()].concat(),
        ));
        self.store.write(batch)?;
        Ok(())
    }
}

impl UtxoView for ChainState {
    fn coin(&self, op: &OutPoint) -> Option<Coin> {
        // Un error de disco se trata como "no existe": el bloque se rechaza, nunca se acepta.
        self.store
            .get(Column::Utxo, &key(op))
            .ok()
            .flatten()
            .and_then(|b| decode_coin(&b).ok())
    }
}

impl CommitIndex for ChainState {
    fn commit_height(&self, c: &Hash48) -> Option<u64> {
        let b = self.store.get(Column::Commits, &c.0).ok().flatten()?;
        Some(u64::from_le_bytes(b.as_slice().try_into().ok()?))
    }
}
