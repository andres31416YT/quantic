//! Mempool. Aplica las reglas de consenso **más** reglas de política más estrictas
//! (estándar): un nodo nunca retransmite algo que no minaría.
//!
//! Política al lanzamiento:
//! * versión de transacción 1 y hojas conocidas (0x01, 0x02) solamente;
//! * tarifa ≥ base vigente · vsize + propina mínima de retransmisión;
//! * reemplazo por tarifa completo (full-RBF) y CPFP desde el lanzamiento (S12); ver issue #17.
//!   Aún no implementado: hoy no se reemplaza ninguna transacción;
//! * tope de memoria de 300 MB; se expulsa la menor propina por vbyte.
#![forbid(unsafe_code)]

use std::collections::{BTreeSet, HashMap};

use quantic_consensus::{UtxoView, fees::split_fee};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Block, Encodable, Hash48, OutPoint, Transaction, TxOut};
use quantic_script::{ScriptFlags, verify_input};
use thiserror::Error;

/// Propina mínima de retransmisión, quanta por vbyte (política).
pub const MIN_RELAY_TIP: u64 = 1;
/// Tope de memoria por defecto.
pub const DEFAULT_MAX_BYTES: usize = 300 * 1024 * 1024;

/// Motivo de rechazo.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MempoolError {
    /// Ya está.
    #[error("ya está en la mempool")]
    Duplicate,
    /// No estándar.
    #[error("no estándar: {0}")]
    NonStandard(&'static str),
    /// Gasta algo ya gastado por otra tx de la mempool.
    #[error("conflicto con otra transacción")]
    Conflict,
    /// Entrada desconocida.
    #[error("entrada faltante")]
    MissingInput,
    /// Tarifa insuficiente.
    #[error("tarifa insuficiente")]
    LowFee,
    /// Firma inválida.
    #[error("firma inválida")]
    BadSignature,
    /// Mempool llena y la tx paga menos que la peor.
    #[error("mempool llena")]
    Full,
}

impl MempoolError {
    /// ¿Inválida por consenso (y no solo por política)? Un par que la retransmite se castiga.
    pub fn is_consensus_invalid(&self) -> bool {
        matches!(self, MempoolError::BadSignature)
    }
}

/// Entrada de la mempool.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Transacción.
    pub tx: Transaction,
    /// Bytes reales.
    pub size: usize,
    /// vbytes.
    pub vsize: u64,
    /// Propina total (tarifa − base · vsize al aceptarla).
    pub tip: u64,
    /// Tarifa total (base + propina).
    pub fee: u64,
    /// wtxid (con testigos): identifica la tx en la retransmisión.
    pub wtxid: Hash48,
}

impl Entry {
    fn tip_rate(&self) -> u64 {
        self.tip / self.vsize.max(1)
    }
}

/// Mempool.
pub struct Mempool {
    entries: HashMap<Hash48, Entry>,
    by_rate: BTreeSet<(u64, Hash48)>,
    spends: HashMap<OutPoint, Hash48>,
    by_wtxid: HashMap<Hash48, Hash48>,
    bytes: usize,
    max_bytes: usize,
}

impl Default for Mempool {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_BYTES)
    }
}

impl Mempool {
    /// Mempool vacía.
    pub fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            by_rate: BTreeSet::new(),
            spends: HashMap::new(),
            by_wtxid: HashMap::new(),
            bytes: 0,
            max_bytes,
        }
    }

    /// Número de transacciones.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// ¿Vacía?
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Vacía la mempool (mantiene el tope).
    pub fn clear(&mut self) {
        *self = Self::new(self.max_bytes);
    }

    /// Bytes ocupados.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Entrada por txid.
    pub fn get(&self, txid: &Hash48) -> Option<&Entry> {
        self.entries.get(txid)
    }

    /// Entrada por wtxid.
    pub fn get_by_wtxid(&self, wtxid: &Hash48) -> Option<&Entry> {
        self.by_wtxid.get(wtxid).and_then(|id| self.entries.get(id))
    }

    /// ¿Está esa wtxid?
    pub fn contains_wtxid(&self, wtxid: &Hash48) -> bool {
        self.by_wtxid.contains_key(wtxid)
    }

    /// Bloque conectado: salen las tx minadas y las que gastan algo que el bloque gastó.
    pub fn remove_for_block(&mut self, b: &Block) {
        for tx in &b.txs {
            self.remove(&ids::txid(tx));
            for i in &tx.inputs {
                if let Some(other) = self.spends.get(&i.prevout).copied() {
                    self.remove(&other);
                }
            }
        }
    }

    /// Valida y acepta una transacción.
    pub fn accept(
        &mut self,
        tx: Transaction,
        view: &impl UtxoView,
        base_fee: u64,
    ) -> Result<Hash48, MempoolError> {
        let id = ids::txid(&tx);
        if self.entries.contains_key(&id) {
            return Err(MempoolError::Duplicate);
        }
        if tx.version != 1 || tx.is_coinbase() {
            return Err(MempoolError::NonStandard("versión o coinbase"));
        }
        let mut spent: Vec<TxOut> = Vec::with_capacity(tx.inputs.len());
        let mut in_sum = Amount::ZERO;
        for i in &tx.inputs {
            if self.spends.contains_key(&i.prevout) {
                return Err(MempoolError::Conflict);
            }
            let c = view.coin(&i.prevout).ok_or(MempoolError::MissingInput)?;
            in_sum = in_sum
                .checked_add(c.out.value)
                .ok_or(MempoolError::NonStandard("montos"))?;
            spent.push(c.out);
        }
        let out_sum = tx
            .outputs
            .iter()
            .try_fold(Amount::ZERO, |a, o| a.checked_add(o.value))
            .ok_or(MempoolError::NonStandard("montos"))?;
        let fee = in_sum.checked_sub(out_sum).ok_or(MempoolError::LowFee)?;
        let vsize = tx.vsize() as u64;
        let (_, tip) = split_fee(fee.0, vsize, base_fee).ok_or(MempoolError::LowFee)?;
        let fee = fee.0;
        if tip < MIN_RELAY_TIP.saturating_mul(vsize) {
            return Err(MempoolError::LowFee);
        }
        let flags = ScriptFlags {
            recovery_active: false,
            discourage_unknown_leaf: true,
        };
        for idx in 0..tx.inputs.len() {
            verify_input(&tx, idx, &spent, flags).map_err(|_| MempoolError::BadSignature)?;
        }
        let entry = Entry {
            size: tx.to_bytes().len(),
            vsize,
            tip,
            fee,
            wtxid: ids::wtxid(&tx),
            tx,
        };
        self.make_room(entry.size, entry.tip_rate())?;
        for i in &entry.tx.inputs {
            self.spends.insert(i.prevout, id);
        }
        self.bytes += entry.size;
        self.by_wtxid.insert(entry.wtxid, id);
        self.by_rate.insert((entry.tip_rate(), id));
        self.entries.insert(id, entry);
        Ok(id)
    }

    fn make_room(&mut self, need: usize, rate: u64) -> Result<(), MempoolError> {
        while self.bytes + need > self.max_bytes {
            let Some(&(worst_rate, worst)) = self.by_rate.iter().next() else {
                return Err(MempoolError::Full);
            };
            if worst_rate >= rate {
                return Err(MempoolError::Full);
            }
            self.remove(&worst);
        }
        Ok(())
    }

    /// Quita una transacción (minada o expulsada).
    pub fn remove(&mut self, id: &Hash48) {
        if let Some(e) = self.entries.remove(id) {
            self.by_rate.remove(&(e.tip_rate(), *id));
            for i in &e.tx.inputs {
                self.spends.remove(&i.prevout);
            }
            self.by_wtxid.remove(&e.wtxid);
            self.bytes -= e.size;
        }
    }

    /// Elige transacciones para una plantilla de bloque: mayor propina por vbyte primero,
    /// sin pasar de `max_bytes` y solo las que pagan la tarifa base `base_fee` vigente (pudo
    /// subir después de aceptarlas).
    pub fn select(&self, max_bytes: usize, base_fee: u64) -> Vec<Transaction> {
        let mut out = Vec::new();
        let mut used = 0usize;
        for (_, id) in self.by_rate.iter().rev() {
            let Some(e) = self.entries.get(id) else {
                continue;
            };
            if used + e.size > max_bytes || e.fee < base_fee.saturating_mul(e.vsize) {
                continue;
            }
            used += e.size;
            out.push(e.tx.clone());
        }
        out
    }
}
