//! Estado compartido del nodo y backend RPC.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use parking_lot::Mutex;
use quantic_chainstate::ChainState;
use quantic_consensus::ChainParams;
use quantic_mempool::Mempool;
use quantic_primitives::{Decodable, Transaction};
use quantic_rpc::{RpcBackend, RpcError};
use serde_json::{Value, json};

/// Nodo.
pub struct Node {
    /// Parámetros de la red.
    pub params: ChainParams,
    /// Estado de la cadena.
    pub chain: ChainState,
    /// Mempool.
    pub mempool: Mutex<Mempool>,
    /// Tarifa base vigente.
    pub base_fee: Mutex<u64>,
    /// Modo seguro: una rama con más trabajo diverge > 20 bloques. No se confirman pagos.
    pub safe_mode: AtomicBool,
}

impl Node {
    /// Nuevo nodo.
    pub fn new(params: ChainParams, chain: ChainState, mempool_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            params,
            chain,
            mempool: Mutex::new(Mempool::new(mempool_bytes)),
            base_fee: Mutex::new(quantic_consensus::fees::MIN_BASE_FEE),
            safe_mode: AtomicBool::new(false),
        })
    }
}

impl RpcBackend for Node {
    fn call(&self, method: &str, params: &[Value]) -> Result<Value, RpcError> {
        match method {
            "getblockchaininfo" => Ok(json!({
                "network": format!("{:?}", self.params.network),
                "safe_mode": self.safe_mode.load(Ordering::SeqCst),
                "base_fee": *self.base_fee.lock(),
            })),
            "getmempoolinfo" => Ok(json!({ "size": self.mempool.lock().len() })),
            "getsafemode" => Ok(json!(self.safe_mode.load(Ordering::SeqCst))),
            "sendrawtransaction" => {
                let hex_tx = params
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid("falta la tx en hex"))?;
                let bytes = hex::decode(hex_tx).map_err(|e| RpcError::invalid(e.to_string()))?;
                let tx = Transaction::from_bytes(&bytes)
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                let fee = *self.base_fee.lock();
                let id = self
                    .mempool
                    .lock()
                    .accept(tx, &self.chain, fee)
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                Ok(json!(id.to_string()))
            }
            // getblock, getauxblock, submitauxblock, getcheckpointstatus, estimatefee, getpeerinfo:
            // ver docs/rpc.md; se implementan en la fase 0 (tareas M0-7 y M0-8).
            m => Err(RpcError::not_found(m)),
        }
    }
}
