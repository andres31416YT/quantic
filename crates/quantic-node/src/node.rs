//! Estado compartido del nodo y backend RPC.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use parking_lot::Mutex;
use quantic_chainstate::ChainState;
use quantic_consensus::ChainParams;
use quantic_mempool::Mempool;
use quantic_p2p::{connman::ConnMan, peer::unix_now};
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
    /// Gestor de conexiones P2P.
    pub connman: Arc<ConnMan>,
}

impl Node {
    /// Nuevo nodo.
    pub fn new(
        params: ChainParams,
        chain: ChainState,
        mempool_bytes: usize,
        connman: Arc<ConnMan>,
    ) -> Arc<Self> {
        Arc::new(Self {
            params,
            chain,
            mempool: Mutex::new(Mempool::new(mempool_bytes)),
            base_fee: Mutex::new(quantic_consensus::fees::MIN_BASE_FEE),
            safe_mode: AtomicBool::new(false),
            connman,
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
            "getpeerinfo" => serde_json::to_value(self.connman.peer_info())
                .map_err(|e| RpcError::invalid(e.to_string())),
            "getconnectioncount" => Ok(json!(self.connman.connection_count())),
            "addnode" => {
                let addr = str_param(params, 0, "dirección ip:puerto")?
                    .parse()
                    .map_err(|_| RpcError::invalid("dirección inválida (use ip:puerto)"))?;
                let cmd = str_param(params, 1, "add | remove | onetry")?;
                self.connman
                    .add_node(addr, cmd)
                    .map_err(RpcError::invalid)?;
                Ok(Value::Null)
            }
            "setban" => {
                let ip: std::net::IpAddr = str_param(params, 0, "ip")?
                    .parse()
                    .map_err(|_| RpcError::invalid("ip inválida"))?;
                match str_param(params, 1, "add | remove")? {
                    "add" => {
                        let secs = params.get(2).and_then(Value::as_u64);
                        self.connman.ban(ip, secs);
                        Ok(Value::Null)
                    }
                    "remove" => {
                        if self.connman.banman().unban(ip) {
                            Ok(Value::Null)
                        } else {
                            Err(RpcError::invalid("esa ip no estaba baneada"))
                        }
                    }
                    other => Err(RpcError::invalid(format!("comando desconocido: {other}"))),
                }
            }
            "listbanned" => Ok(Value::Array(
                self.connman
                    .banman()
                    .list(unix_now())
                    .into_iter()
                    .map(|(ip, until)| json!({"address": ip.to_string(), "banned_until": until}))
                    .collect(),
            )),
            "clearbanned" => {
                self.connman.banman().clear();
                Ok(Value::Null)
            }
            // getblock, getauxblock, submitauxblock, getcheckpointstatus, estimatefee:
            // ver docs/rpc.md; se implementan en la fase 0 (tareas M0-7 y M0-8).
            m => Err(RpcError::not_found(m)),
        }
    }
}

fn str_param<'a>(params: &'a [Value], i: usize, what: &str) -> Result<&'a str, RpcError> {
    params
        .get(i)
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid(format!("falta el parámetro {}: {what}", i + 1)))
}
