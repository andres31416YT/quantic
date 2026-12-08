//! Estado compartido del nodo y backend RPC.
use std::sync::Arc;

use parking_lot::Mutex;
use quantic_chainstate::{
    Chain,
    chain::{ChainTip, TipStatus},
    index::BlockIndexEntry,
};
use quantic_consensus::ChainParams;
use quantic_mempool::Mempool;
use quantic_node::auxblock::{AuxTemplates, AuxWork};
use quantic_p2p::{connman::ConnMan, peer::unix_now};
use quantic_primitives::{AuxPow, Decodable, Hash48, Transaction};
use quantic_rpc::{RpcBackend, RpcError};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Opciones del nodo que vienen de la configuración.
#[derive(Clone, Copy, Debug, Default)]
pub struct NodeOptions {
    /// Dirección que cobra los bloques de `getauxblock` sin dirección.
    pub mining_to: Option<Hash48>,
    /// Modo poda (`prune_mb` > 0): habilita `pruneblockchain`.
    pub prune: bool,
}

/// Nodo.
pub struct Node {
    /// Parámetros de la red.
    pub params: ChainParams,
    /// Cadena: índice, UTXO y elección de la mejor punta (compartida con la sincronización).
    pub chain: Arc<Mutex<Chain>>,
    /// Mempool (compartida con la retransmisión).
    pub mempool: Arc<Mutex<Mempool>>,
    /// Gestor de conexiones P2P.
    pub connman: Arc<ConnMan>,
    /// wtxid de transacciones propias aceptadas, para anunciarlas.
    pub announce: mpsc::Sender<Hash48>,
    /// Dirección que cobra los bloques de `getauxblock` sin dirección.
    pub mining_to: Option<Hash48>,
    /// Plantillas de minería fusionada entregadas.
    aux: Mutex<AuxTemplates>,
    /// Modo poda (`prune_mb` > 0): habilita `pruneblockchain`.
    pub prune: bool,
}

impl Node {
    /// Nuevo nodo.
    pub fn new(
        params: ChainParams,
        chain: Arc<Mutex<Chain>>,
        mempool: Arc<Mutex<Mempool>>,
        connman: Arc<ConnMan>,
        announce: mpsc::Sender<Hash48>,
        opts: NodeOptions,
    ) -> Arc<Self> {
        Arc::new(Self {
            params,
            chain,
            mempool,
            connman,
            announce,
            mining_to: opts.mining_to,
            aux: Mutex::new(AuxTemplates::default()),
            prune: opts.prune,
        })
    }

    /// Tarifa base que debe pagar una tx para entrar en el próximo bloque.
    fn base_fee(chain: &Chain) -> u64 {
        chain
            .next_block_base_fee()
            .unwrap_or(quantic_consensus::fees::MIN_BASE_FEE)
    }
}

impl RpcBackend for Node {
    fn call(&self, method: &str, params: &[Value]) -> Result<Value, RpcError> {
        match method {
            "getblockchaininfo" => {
                let c = self.chain.lock();
                Ok(json!({
                    "network": format!("{:?}", self.params.network),
                    "blocks": c.tip().map(|t| t.height),
                    "bestblockhash": c.tip().map(|t| t.id.to_string()),
                    "chainwork": c.tip().map(|t| format!("{:x}", t.chainwork)),
                    "headers": c.index().len(),
                    "safe_mode": c.safe_mode().is_some(),
                    "base_fee": Self::base_fee(&c),
                    "pruned": self.prune,
                    "pruneheight": c.prune_height().map_err(|e| RpcError::invalid(e.to_string()))?,
                    "size_on_disk": c.stored_block_bytes(),
                }))
            }
            "pruneblockchain" => {
                if !self.prune {
                    return Err(RpcError::invalid(
                        "el nodo no está en modo poda (prune_mb = 0)",
                    ));
                }
                let h = params
                    .first()
                    .and_then(Value::as_u64)
                    .ok_or_else(|| RpcError::invalid("falta la altura"))?;
                let mut c = self.chain.lock();
                c.prune_up_to(h)
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                Ok(json!(
                    c.prune_height()
                        .map_err(|e| RpcError::invalid(e.to_string()))?
                ))
            }
            "getmempoolinfo" => {
                let mp = self.mempool.lock();
                Ok(json!({
                    "size": mp.len(),
                    "bytes": mp.bytes(),
                    "min_tip_rate": mp.min_tip_rate(),
                }))
            }
            "estimatefee" => {
                let target = params.first().and_then(Value::as_u64).unwrap_or(6);
                if !(1..=1_008).contains(&target) {
                    return Err(RpcError::invalid("objetivo entre 1 y 1008 bloques"));
                }
                let target = u32::try_from(target).unwrap_or(12);
                let tip = self
                    .mempool
                    .lock()
                    .estimator()
                    .estimate(target)
                    .ok_or_else(|| RpcError::invalid("sin datos suficientes para estimar"))?;
                let blocks = quantic_mempool::estimator::TARGETS
                    .iter()
                    .copied()
                    .find(|t| *t >= target)
                    .unwrap_or(12);
                let base = Self::base_fee(&self.chain.lock());
                Ok(json!({
                    "blocks": blocks,
                    "tip_rate": tip,
                    "base_fee": base,
                    "fee_rate": base.saturating_add(tip),
                }))
            }
            "submitpackage" => {
                let parent = tx_param(params, 0)?;
                let child = tx_param(params, 1)?;
                let (pw, cw) = (
                    quantic_crypto::ids::wtxid(&parent),
                    quantic_crypto::ids::wtxid(&child),
                );
                let chain = self.chain.lock();
                let (p, c) = self
                    .mempool
                    .lock()
                    .accept_package(
                        parent,
                        child,
                        chain.state(),
                        &quantic_node::pool::accept_ctx(&chain),
                    )
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                let _ = self.announce.try_send(pw);
                let _ = self.announce.try_send(cw);
                Ok(json!([p.to_string(), c.to_string()]))
            }
            "getsafemode" => {
                let c = self.chain.lock();
                Ok(match c.safe_mode() {
                    None => json!(false),
                    Some(s) => json!({
                        "fork_height": s.fork_height,
                        "depth": s.depth,
                        "candidate": s.candidate.to_string(),
                    }),
                })
            }
            "getbestblockhash" => self
                .chain
                .lock()
                .tip()
                .map(|t| json!(t.id.to_string()))
                .ok_or_else(|| RpcError::invalid("la red no tiene génesis todavía")),
            "getblockhash" => {
                let h = params
                    .first()
                    .and_then(Value::as_u64)
                    .ok_or_else(|| RpcError::invalid("falta la altura"))?;
                self.chain
                    .lock()
                    .hash_at(h)
                    .map(|id| json!(id.to_string()))
                    .ok_or_else(|| RpcError::invalid("altura fuera de la cadena activa"))
            }
            "getblockheader" => {
                let id = hash_param(params, 0)?;
                let c = self.chain.lock();
                let e = c
                    .entry(&id)
                    .ok_or_else(|| RpcError::invalid("bloque desconocido"))?;
                Ok(header_json(e, c.index().is_active(&id), c.height()))
            }
            "getchaintips" => Ok(Value::Array(
                self.chain
                    .lock()
                    .chain_tips()
                    .iter()
                    .map(tip_json)
                    .collect(),
            )),
            "generatetoaddress" => self.generate(params),
            // Con 2 parámetros (id, auxpow) entrega, como en Namecoin; si no, pide trabajo.
            "getauxblock" if params.len() >= 2 => self.submit_aux(params),
            "getauxblock" | "createauxblock" => self.create_aux(params),
            "submitauxblock" => self.submit_aux(params),
            "getcheckpointstatus" => {
                let c = self.chain.lock();
                let p = c.params();
                let base = json!({
                    "signers": p.checkpoint_signers.len(),
                    "threshold": p.checkpoint_threshold,
                    "interval": p.checkpoint_interval,
                    "validity": p.checkpoint_validity,
                });
                let Some(cp) = c.latest_checkpoint() else {
                    let mut v = base;
                    v["checkpoint"] = Value::Null;
                    return Ok(v);
                };
                let mut v = base;
                v["checkpoint"] = json!({
                    "height": cp.height,
                    "hash": cp.block_id.to_string(),
                    "signed_by": cp.sigs.iter().map(|s| s.signer).collect::<Vec<_>>(),
                    "expires_at_height": cp.height.saturating_add(p.checkpoint_validity),
                    "in_active_chain": c.hash_at(cp.height) == Some(cp.block_id),
                });
                Ok(v)
            }
            "submitcheckpoint" => {
                let raw = hex::decode(str_param(params, 0, "checkpoint en hex")?)
                    .map_err(|_| RpcError::invalid("hex inválido"))?;
                let cp = quantic_consensus::checkpoint::Checkpoint::from_bytes(&raw)
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                let mut c = self.chain.lock();
                if c.has_checkpoint(cp.height, &cp.block_id) {
                    return Ok(json!(false));
                }
                let ok = c
                    .add_checkpoint(&cp, unix_now())
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                if !ok {
                    return Err(RpcError::invalid(
                        "firmas insuficientes o inválidas para esta red",
                    ));
                }
                quantic_node::pool::update_mempool(&mut c, &mut self.mempool.lock());
                self.connman.set_tip(c.height());
                Ok(json!(true))
            }
            "sendrawtransaction" => {
                let hex_tx = params
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| RpcError::invalid("falta la tx en hex"))?;
                let bytes = hex::decode(hex_tx).map_err(|e| RpcError::invalid(e.to_string()))?;
                let tx = Transaction::from_bytes(&bytes)
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                let wtxid = quantic_crypto::ids::wtxid(&tx);
                let chain = self.chain.lock();
                let id = self
                    .mempool
                    .lock()
                    .accept(tx, chain.state(), &quantic_node::pool::accept_ctx(&chain))
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                // Cola llena: la tx queda en la mempool y se anunciará cuando un par la pida o
                // en el próximo bloque; no se bloquea el RPC.
                let _ = self.announce.try_send(wtxid);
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
            // getblock, getrawtransaction: ver docs/rpc.md; se implementan en la fase 0
            // (tarea M0-7).
            m => Err(RpcError::not_found(m)),
        }
    }
}

/// Tope de bloques por llamada a `generatetoaddress`.
const MAX_GENERATE: u64 = 1_000;

impl Node {
    /// `generatetoaddress n dirección` (solo regtest).
    fn generate(&self, params: &[Value]) -> Result<Value, RpcError> {
        if !self.params.pow_no_retarget {
            return Err(RpcError::invalid(
                "generatetoaddress solo existe en regtest",
            ));
        }
        let n = params
            .first()
            .and_then(Value::as_u64)
            .ok_or_else(|| RpcError::invalid("falta la cantidad de bloques"))?;
        if n > MAX_GENERATE {
            return Err(RpcError::invalid(format!(
                "como mucho {MAX_GENERATE} por llamada"
            )));
        }
        let addr = str_param(params, 1, "dirección")?;
        let to = quantic_wallet::address::decode(self.params.hrp, addr)
            .ok_or_else(|| RpcError::invalid("dirección inválida para esta red"))?;
        let mut out = Vec::new();
        let mut c = self.chain.lock();
        for _ in 0..n {
            let now = unix_now();
            let txs = {
                let limit = c.next_block_size_limits().map_or(0, |l| l.0);
                // Margen para el encabezado y la coinbase.
                let room = usize::try_from(limit.saturating_sub(64 * 1024)).unwrap_or(0);
                self.mempool.lock().select(room, Self::base_fee(&c))
            };
            let b = c
                .mine_regtest_block_with(to, txs, now)
                .map_err(|e| RpcError::invalid(e.to_string()))?;
            c.process_block(&b, now)
                .map_err(|e| RpcError::invalid(e.to_string()))?;
            quantic_node::pool::update_mempool(&mut c, &mut self.mempool.lock());
            out.push(json!(quantic_crypto::ids::block_id(&b.header).to_string()));
        }
        self.connman.set_tip(c.height());
        Ok(Value::Array(out))
    }
}

impl Node {
    /// `getauxblock [dirección]`: trabajo para un pool.
    fn create_aux(&self, params: &[Value]) -> Result<Value, RpcError> {
        let to = match params.first().and_then(Value::as_str) {
            Some(a) => quantic_wallet::address::decode(self.params.hrp, a)
                .ok_or_else(|| RpcError::invalid("dirección inválida para esta red"))?,
            None => self.mining_to.ok_or_else(|| {
                RpcError::invalid("falta la dirección (o configure mining_address)")
            })?,
        };
        let c = self.chain.lock();
        let w = self
            .aux
            .lock()
            .create(&c, &self.mempool.lock(), to, unix_now())
            .map_err(RpcError::invalid)?;
        Ok(aux_json(&w))
    }

    /// `submitauxblock id auxpow`: entrega la prueba.
    fn submit_aux(&self, params: &[Value]) -> Result<Value, RpcError> {
        let id = hash_param(params, 0)?;
        let raw = hex::decode(str_param(params, 1, "auxpow en hex")?)
            .map_err(|_| RpcError::invalid("hex inválido"))?;
        let mut r = quantic_primitives::encode::Reader::new(&raw);
        let aux = AuxPow::decode(&mut r).map_err(|e| RpcError::invalid(e.to_string()))?;
        if !r.is_empty() {
            return Err(RpcError::invalid("bytes de más después de la auxpow"));
        }
        let mut c = self.chain.lock();
        self.aux
            .lock()
            .submit(&mut c, &id, aux, unix_now())
            .map_err(RpcError::invalid)?;
        quantic_node::pool::update_mempool(&mut c, &mut self.mempool.lock());
        self.connman.set_tip(c.height());
        Ok(json!(true))
    }
}

fn aux_json(w: &AuxWork) -> Value {
    json!({
        "hash": w.id.to_string(),
        "previousblockhash": w.prev.to_string(),
        "height": w.height,
        "bits": format!("{:08x}", w.bits),
        "target": hex::encode(w.target),
        "coinbasevalue": w.coinbase_value,
        "commitment": hex::encode(&w.commitment),
        "transactions": w.tx_count,
    })
}

fn tx_param(params: &[Value], i: usize) -> Result<Transaction, RpcError> {
    let s = str_param(params, i, "tx en hex")?;
    let b = hex::decode(s).map_err(|_| RpcError::invalid("hex inválido"))?;
    Transaction::from_bytes(&b).map_err(|e| RpcError::invalid(e.to_string()))
}

fn hash_param(params: &[Value], i: usize) -> Result<Hash48, RpcError> {
    let s = str_param(params, i, "id de bloque en hex")?;
    let b = hex::decode(s).map_err(|_| RpcError::invalid("hex inválido"))?;
    Hash48::from_slice(&b).ok_or_else(|| RpcError::invalid("el id tiene 48 bytes"))
}

fn header_json(e: &BlockIndexEntry, active: bool, tip_height: u64) -> Value {
    json!({
        "hash": e.id.to_string(),
        "height": e.height,
        "confirmations": if active { (tip_height - e.height + 1) as i64 } else { -1 },
        "version": e.header.version,
        "previousblockhash": e.header.prev_block.to_string(),
        "merkleroot": e.header.merkle_root.to_string(),
        "witnessroot": e.header.witness_root.to_string(),
        "time": e.header.time,
        "bits": format!("{:08x}", e.header.bits),
        "nonce": e.header.nonce,
        "chainwork": format!("{:x}", e.chainwork),
        "status": e.status,
    })
}

fn tip_json(t: &ChainTip) -> Value {
    json!({
        "height": t.height,
        "hash": t.id.to_string(),
        "branchlen": t.branch_len,
        "status": match t.status {
            TipStatus::Active => "active",
            TipStatus::ValidFork => "valid-fork",
            TipStatus::HeadersOnly => "headers-only",
            TipStatus::Invalid => "invalid",
        },
    })
}

fn str_param<'a>(params: &'a [Value], i: usize, what: &str) -> Result<&'a str, RpcError> {
    params
        .get(i)
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::invalid(format!("falta el parámetro {}: {what}", i + 1)))
}
