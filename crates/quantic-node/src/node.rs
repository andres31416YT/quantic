//! Estado compartido del nodo y backend RPC.
use std::sync::Arc;

use parking_lot::Mutex;
use quantic_chainstate::index::status;
use quantic_chainstate::{
    Chain,
    chain::{ChainTip, TipStatus},
    index::BlockIndexEntry,
};
use quantic_consensus::ChainParams;
use quantic_consensus::validation::UtxoView;
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_node::auxblock::{AuxTemplates, AuxWork};
use quantic_p2p::{connman::ConnMan, peer::unix_now};
use quantic_primitives::{AuxPow, Block, Decodable, Encodable, Hash48, OutPoint, Transaction};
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
    /// Punta publicada para `blocknotify` y `waitfor*`.
    pub avisos: Arc<quantic_node::avisos::Avisos>,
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
        let avisos = quantic_node::avisos::Avisos::new(&chain.lock());
        Arc::new(Self {
            avisos,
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
    fn call_async(&self, method: &str, params: &[Value]) -> Option<quantic_rpc::RpcFuture> {
        use quantic_node::avisos::plazo;
        let ms = |i: usize| -> Result<Option<u64>, RpcError> {
            match params.get(i) {
                None | Some(Value::Null) => Ok(None),
                Some(v) => v
                    .as_u64()
                    .map(Some)
                    .ok_or_else(|| RpcError::invalid("el plazo va en milisegundos")),
            }
        };
        let avisos = self.avisos.clone();
        let f: quantic_rpc::RpcFuture = match method {
            "waitfornewblock" => {
                let t = ms(0).map(plazo);
                Box::pin(async move {
                    let tip = avisos.wait_new_block(t?).await.map_err(RpcError::invalid)?;
                    Ok(tip.json())
                })
            }
            "waitforblockheight" => {
                let h = params
                    .first()
                    .and_then(Value::as_u64)
                    .ok_or_else(|| RpcError::invalid("falta la altura"));
                let t = ms(1).map(plazo);
                Box::pin(async move {
                    let tip = avisos
                        .wait_height(h?, t?)
                        .await
                        .map_err(RpcError::invalid)?;
                    Ok(tip.json())
                })
            }
            _ => return None,
        };
        Some(f)
    }

    fn call(&self, method: &str, params: &[Value]) -> Result<Value, RpcError> {
        match method {
            "getblockchaininfo" => {
                let c = self.chain.lock();
                Ok(json!({
                    "network": format!("{:?}", self.params.network),
                    "blocks": c.tip().map(|t| t.height),
                    "bestblockhash": c.tip().map(|t| t.id.to_string()),
                    "chainwork": c.tip().map(|t| format!("{:x}", t.chainwork)),
                    // Altura del mejor encabezado válido (puede ir por delante de `blocks`
                    // mientras se descargan los cuerpos), no la cantidad de encabezados.
                    "headers": c.best_header().map(|e| e.height),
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
            "getblock" => self.get_block(params),
            "getrawtransaction" => self.get_raw_transaction(params),
            "getrawmempool" => {
                let verbose = bool_param(params, 0)?;
                let mp = self.mempool.lock();
                if !verbose {
                    return Ok(Value::Array(
                        mp.entries()
                            .map(|e| json!(ids::txid(&e.tx).to_string()))
                            .collect(),
                    ));
                }
                let mut m = serde_json::Map::new();
                for e in mp.entries() {
                    m.insert(
                        ids::txid(&e.tx).to_string(),
                        json!({
                            "wtxid": e.wtxid.to_string(),
                            "vsize": e.vsize,
                            "fee": e.fee,
                            "tip": e.tip,
                            "height": e.height,
                        }),
                    );
                }
                Ok(Value::Object(m))
            }
            "gettxout" => {
                let txid = hash_param(params, 0)?;
                let vout = params
                    .get(1)
                    .and_then(Value::as_u64)
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| {
                        RpcError::invalid("falta el parámetro 2: índice de la salida")
                    })?;
                let include_mempool = params.get(2).and_then(Value::as_bool).unwrap_or(true);
                let op = OutPoint { txid, vout };
                let c = self.chain.lock();
                let Some(coin) = c.state().coin(&op) else {
                    return Ok(Value::Null);
                };
                if include_mempool
                    && self
                        .mempool
                        .lock()
                        .entries()
                        .any(|e| e.tx.inputs.iter().any(|i| i.prevout == op))
                {
                    return Ok(Value::Null);
                }
                let tip = c.tip();
                Ok(json!({
                    "bestblock": tip.map(|t| t.id.to_string()),
                    "confirmations": tip.map_or(0, |t| t.height.saturating_sub(coin.height) + 1),
                    "value": coin.out.value.0,
                    "commitment": coin.out.commitment.to_string(),
                    "coinbase": coin.coinbase,
                    "height": coin.height,
                }))
            }
            "getchaintips" => Ok(Value::Array(
                self.chain
                    .lock()
                    .chain_tips()
                    .iter()
                    .map(tip_json)
                    .collect(),
            )),
            "scanutxos" | "scanhistory" => {
                let cs = quantic_node::cartera::parse_commitments(params.first())
                    .map_err(RpcError::invalid)?;
                let c = self.chain.lock();
                let mp = self.mempool.lock();
                if method == "scanutxos" {
                    quantic_node::cartera::scan_utxos(&c, &mp, &cs)
                } else {
                    quantic_node::cartera::scan_history(&c, &mp, &cs)
                }
                .map_err(RpcError::invalid)
            }
            "getaddressutxos" => {
                let c = self.chain.lock();
                quantic_node::indices::get_address_utxos(&c, params.first())
                    .map_err(RpcError::invalid)
            }
            "getaddresstxids" => {
                let c = self.chain.lock();
                quantic_node::indices::get_address_txids(&c, params).map_err(RpcError::invalid)
            }
            "getaddressbalance" => {
                let c = self.chain.lock();
                quantic_node::indices::get_address_balance(&c, params.first())
                    .map_err(RpcError::invalid)
            }
            "getindexinfo" => Ok(quantic_node::indices::get_index_info(&self.chain.lock())),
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
                {
                    let mut mp = self.mempool.lock();
                    quantic_node::pool::update_mempool(&mut c, &mut mp);
                    self.avisos.despues(&c, &mut mp);
                }
                self.connman.set_tip(c.height());
                Ok(json!(true))
            }
            "validateaddress" => quantic_node::crudas::validate_address(&self.chain.lock(), params)
                .map_err(RpcError::invalid),
            "decoderawtransaction" => {
                quantic_node::crudas::decode_raw_transaction(params).map_err(RpcError::invalid)
            }
            "createrawtransaction" => {
                let tx = quantic_node::crudas::build_raw(&self.chain.lock(), params)
                    .map_err(RpcError::invalid)?;
                Ok(json!(hex::encode(tx.to_bytes())))
            }
            "importaddresses" => {
                quantic_node::vigilada::import_addresses(&mut self.chain.lock(), params)
                    .map_err(RpcError::invalid)
            }
            "getnewaddress" => quantic_node::vigilada::get_new_address(&self.chain.lock(), params)
                .map_err(RpcError::invalid),
            "getwalletinfo" => quantic_node::vigilada::get_wallet_info(&self.chain.lock())
                .map_err(RpcError::invalid),
            "getbalance"
            | "listunspent"
            | "getreceivedbyaddress"
            | "listreceivedbyaddress"
            | "gettransaction"
            | "listtransactions"
            | "walletcreatefundedqpsbt"
            | "listsinceblock" => {
                use quantic_node::vigilada as v;
                let c = self.chain.lock();
                let mp = self.mempool.lock();
                match method {
                    "getbalance" => v::get_balance(&c, &mp, params),
                    "listunspent" => v::list_unspent(&c, &mp, params),
                    "getreceivedbyaddress" => v::get_received_by_address(&c, &mp, params),
                    "listreceivedbyaddress" => v::list_received_by_address(&c, &mp, params),
                    "gettransaction" => v::get_transaction(&c, &mp, params),
                    "listtransactions" => v::list_transactions(&c, &mp, params),
                    "walletcreatefundedqpsbt" => v::wallet_create_funded_qpsbt(&c, &mp, params),
                    _ => v::list_since_block(&c, &mp, params),
                }
                .map_err(RpcError::invalid)
            }
            "createqpsbt" => {
                let c = self.chain.lock();
                let q = quantic_node::crudas::create_qpsbt(&c, &self.mempool.lock(), params)
                    .map_err(RpcError::invalid)?;
                Ok(json!(q.to_hex()))
            }
            "decodeqpsbt" => quantic_node::crudas::decode_qpsbt(&self.chain.lock(), params)
                .map_err(RpcError::invalid),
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
                let mut mp = self.mempool.lock();
                let id = mp
                    .accept(tx, chain.state(), &quantic_node::pool::accept_ctx(&chain))
                    .map_err(|e| RpcError::invalid(e.to_string()))?;
                self.avisos.despues(&chain, &mut mp);
                drop(mp);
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
        let mut rechazado = None;
        let mut c = self.chain.lock();
        for _ in 0..n {
            let now = unix_now();
            let txs = {
                // Solo la zona sin penalización, como `getauxblock`: la coinbase cobra el
                // subsidio entero, y por encima de esa zona el bloque sería inválido (C8).
                let limit = c.next_block_size_limits().map_or(0, |l| l.1);
                // Margen para el encabezado y la coinbase.
                let room = usize::try_from(limit.saturating_sub(64 * 1024)).unwrap_or(0);
                self.mempool.lock().select(room, Self::base_fee(&c))
            };
            let b = c
                .mine_regtest_block_with(to, txs, now)
                .map_err(|e| RpcError::invalid(e.to_string()))?;
            c.process_block(&b, now)
                .map_err(|e| RpcError::invalid(e.to_string()))?;
            // Un bloque que no conecta no es un error de `process_block`: hay que mirar la punta.
            let id = quantic_crypto::ids::block_id(&b.header);
            if c.tip().map(|t| t.id) != Some(id) {
                rechazado = Some(id);
                break;
            }
            {
                let mut mp = self.mempool.lock();
                quantic_node::pool::update_mempool(&mut c, &mut mp);
                self.avisos.despues(&c, &mut mp);
            }
            out.push(json!(id.to_string()));
        }
        self.connman.set_tip(c.height());
        match rechazado {
            None => Ok(Value::Array(out)),
            Some(id) => Err(RpcError::invalid(format!(
                "el nodo no aceptó como punta el bloque que minó ({id}); la causa está en su \
                 registro. Bloques minados antes en esta llamada: {}; altura: {}",
                out.len(),
                c.height()
            ))),
        }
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
        {
            let mut mp = self.mempool.lock();
            quantic_node::pool::update_mempool(&mut c, &mut mp);
            self.avisos.despues(&c, &mut mp);
        }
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

impl Node {
    /// `getblock id [verbosidad]`: 0 = hex, 1 = encabezado y txids, 2 = con las tx enteras.
    fn get_block(&self, params: &[Value]) -> Result<Value, RpcError> {
        let id = hash_param(params, 0)?;
        let verbosity = params.get(1).and_then(Value::as_u64).unwrap_or(1);
        if verbosity > 2 {
            return Err(RpcError::invalid("verbosidad 0, 1 o 2"));
        }
        let c = self.chain.lock();
        let e = c
            .entry(&id)
            .ok_or_else(|| RpcError::invalid("bloque desconocido"))?;
        let b = Self::stored_block(&c, &id)?;
        if verbosity == 0 {
            return Ok(json!(hex::encode(b.to_bytes())));
        }
        let mut v = header_json(e, c.index().is_active(&id), c.height());
        v["size"] = json!(e.size);
        v["vsize"] = json!(e.vbytes);
        v["ntx"] = json!(b.txs.len());
        v["tx"] = if verbosity == 1 {
            b.txs
                .iter()
                .map(|t| json!(ids::txid(t).to_string()))
                .collect()
        } else {
            b.txs.iter().map(tx_json).collect()
        };
        if let Some(next) = c
            .index()
            .is_active(&id)
            .then(|| c.hash_at(e.height + 1))
            .flatten()
        {
            v["nextblockhash"] = json!(next.to_string());
        }
        Ok(v)
    }

    /// El bloque guardado, o por qué no está (podado, solo encabezado).
    fn stored_block(c: &Chain, id: &Hash48) -> Result<Block, RpcError> {
        if let Some(b) = c.block(id).map_err(|e| RpcError::invalid(e.to_string()))? {
            return Ok(b);
        }
        let pruned = c.entry(id).is_some_and(|e| e.has(status::PRUNED));
        Err(RpcError::invalid(if pruned {
            "bloque podado: este nodo ya no lo tiene (ver docs/poda.md)"
        } else {
            "solo tenemos el encabezado de este bloque"
        }))
    }

    /// `getrawtransaction txid [detallado] [id de bloque]`. Busca en la mempool y, si se da, en
    /// ese bloque. No hay índice de transacciones: sin el id del bloque, una tx confirmada no
    /// se encuentra.
    fn get_raw_transaction(&self, params: &[Value]) -> Result<Value, RpcError> {
        let txid = hash_param(params, 0)?;
        let verbose = bool_param(params, 1)?;
        let in_block = match params.get(2) {
            None | Some(Value::Null) => None,
            Some(_) => Some(hash_param(params, 2)?),
        };
        let (tx, block) = match in_block {
            None => {
                let in_mempool = self.mempool.lock().get(&txid).map(|e| e.tx.clone());
                match in_mempool {
                    Some(tx) => (tx, None),
                    None => {
                        let c = self.chain.lock();
                        if !c.state().indices().tx {
                            return Err(RpcError::invalid(
                                "no está en la mempool; sin índice de transacciones \
                                 (txindex = true), para una tx confirmada hay que dar el id \
                                 del bloque (tercer parámetro)",
                            ));
                        }
                        let loc = c
                            .state()
                            .tx_location(&txid)
                            .map_err(|e| RpcError::invalid(e.to_string()))?
                            .ok_or_else(|| {
                                RpcError::invalid("no está en la mempool ni en la cadena activa")
                            })?;
                        let b = Self::stored_block(&c, &loc.block)?;
                        let tx = b
                            .txs
                            .into_iter()
                            .nth(loc.position as usize)
                            .filter(|t| ids::txid(t) == txid)
                            .ok_or_else(|| {
                                RpcError::invalid("txindex no coincide con el bloque")
                            })?;
                        let conf = c.height().saturating_sub(loc.height) + 1;
                        (tx, Some((loc.block, conf)))
                    }
                }
            }
            Some(bid) => {
                let c = self.chain.lock();
                c.entry(&bid)
                    .ok_or_else(|| RpcError::invalid("bloque desconocido"))?;
                let b = Self::stored_block(&c, &bid)?;
                let tx = b
                    .txs
                    .into_iter()
                    .find(|t| ids::txid(t) == txid)
                    .ok_or_else(|| RpcError::invalid("la tx no está en ese bloque"))?;
                let conf = c
                    .entry(&bid)
                    .filter(|_| c.index().is_active(&bid))
                    .map_or(0, |e| c.height().saturating_sub(e.height) + 1);
                (tx, Some((bid, conf)))
            }
        };
        if !verbose {
            return Ok(json!(hex::encode(tx.to_bytes())));
        }
        let mut v = tx_json(&tx);
        v["hex"] = json!(hex::encode(tx.to_bytes()));
        match block {
            Some((bid, conf)) => {
                v["blockhash"] = json!(bid.to_string());
                v["confirmations"] = json!(conf);
            }
            None => v["in_mempool"] = json!(true),
        }
        Ok(v)
    }
}

use quantic_node::crudas::tx_json;

/// Booleano opcional (`true`/`false`, o 0/1 como en Bitcoin Core). Falta = `false`.
fn bool_param(params: &[Value], i: usize) -> Result<bool, RpcError> {
    match params.get(i) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(v) => match v.as_u64() {
            Some(0) => Ok(false),
            Some(1) => Ok(true),
            _ => Err(RpcError::invalid(format!(
                "el parámetro {} es true/false o 0/1",
                i + 1
            ))),
        },
    }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use quantic_chainstate::chain::MIN_BLOCKS_TO_KEEP;
    use quantic_p2p::{
        banman::BanMan,
        connman::ConnManConfig,
        peer::{LocalNonces, NODE_NETWORK, PeerContext, Timeouts},
    };
    use quantic_primitives::{Amount, TxIn, TxOut, Witness};
    use quantic_storage::MemoryStore;
    use quantic_wallet::{
        Wallet,
        builder::{commitment, sign_input},
        keys::AccountKeys,
    };

    use super::*;

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                            abandon abandon abandon abandon abandon abandon abandon abandon \
                            abandon abandon abandon abandon abandon abandon abandon art";

    fn keys() -> AccountKeys {
        Wallet::from_mnemonic(MNEMONIC, "")
            .unwrap()
            .keys(
                &quantic_wallet::WalletPath::receive(ChainParams::regtest().bip44_coin_type, 0, 0)
                    .unwrap(),
                ChainParams::regtest().recovery_params,
            )
            .unwrap()
    }

    /// Nodo de regtest en memoria con `n` bloques pagados a `keys()`. Devuelve las coinbase.
    fn node(n: u64, prune: bool) -> (Arc<Node>, Vec<Transaction>) {
        let params = ChainParams::regtest();
        let mut c = Chain::open(Arc::new(MemoryStore::default()), params.clone()).unwrap();
        let to = commitment(&keys());
        let now = unix_now();
        let mut cbs = Vec::new();
        for i in 0..n {
            let b = c
                .mine_regtest_block_with(to, Vec::new(), now - n + i)
                .unwrap();
            c.process_block(&b, now).unwrap();
            cbs.push(b.txs[0].clone());
        }
        let ctx = PeerContext {
            params: params.clone(),
            height: Arc::new(AtomicU64::new(0)),
            addr_from: "127.0.0.1:1".parse().unwrap(),
            relay: true,
            nonces: Arc::new(LocalNonces::default()),
            banman: Arc::new(BanMan::in_memory()),
            timeouts: Timeouts::default(),
            services: NODE_NETWORK,
        };
        let (tx, _rx) = mpsc::channel(8);
        let cm = ConnMan::start(ctx, ConnManConfig::default(), tx);
        let (announce, _local) = mpsc::channel(8);
        let node = Node::new(
            params,
            Arc::new(Mutex::new(c)),
            Arc::new(Mutex::new(Mempool::default())),
            cm,
            announce,
            NodeOptions {
                mining_to: None,
                prune,
            },
        );
        (node, cbs)
    }

    fn spend(node: &Node, prev: &Transaction) -> Transaction {
        let base = node.chain.lock().next_block_base_fee().unwrap();
        let out = prev.outputs[0].clone();
        let mut tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: ids::txid(prev),
                    vout: 0,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(
                Amount(out.value.0 - 2_100 * (base + 3)),
                commitment(&keys()),
            )],
            lock_time: 0,
            extensions: Vec::new(),
        };
        sign_input(&mut tx, 0, &[out], &keys()).unwrap();
        tx
    }

    fn call(n: &Node, m: &str, p: Value) -> Result<Value, RpcError> {
        n.call(m, p.as_array().unwrap())
    }

    fn err(r: Result<Value, RpcError>) -> String {
        format!("{:?}", r.unwrap_err())
    }

    /// Una moneda que solo existe para quien llena la mempool en la prueba.
    struct MonedaInventada(OutPoint, quantic_consensus::validation::Coin);

    impl quantic_consensus::UtxoView for MonedaInventada {
        fn coin(&self, op: &OutPoint) -> Option<quantic_consensus::validation::Coin> {
            (*op == self.0).then(|| self.1.clone())
        }
    }

    /// #103: si el nodo rechaza el bloque que minó, `generatetoaddress` da un error, nunca
    /// éxito con el id de un bloque que no está en la cadena.
    #[tokio::test]
    async fn generatetoaddress_da_error_si_el_nodo_rechaza_su_bloque() {
        let (n, cbs) = node(110, false);
        let a = quantic_wallet::address::encode("rqt", &commitment(&keys())).unwrap();
        // Una tx que gasta una moneda que no está en el UTXO: el bloque que la lleve es inválido.
        let mut falsa = cbs[0].clone();
        falsa.lock_time = 9_999;
        let tx = spend(&n, &falsa);
        let vista = MonedaInventada(
            tx.inputs[0].prevout,
            quantic_consensus::validation::Coin {
                out: falsa.outputs[0].clone(),
                height: 1,
                coinbase: false,
            },
        );
        {
            let c = n.chain.lock();
            let ctx = quantic_node::pool::accept_ctx(&c);
            n.mempool.lock().accept(tx, &vista, &ctx).unwrap();
        }
        let antes = call(&n, "getbestblockhash", json!([])).unwrap();
        let e = err(call(&n, "generatetoaddress", json!([3, a])));
        assert!(e.contains("no aceptó como punta el bloque que minó"), "{e}");
        assert!(e.contains("en esta llamada: 0; altura: 110"), "{e}");
        assert_eq!(call(&n, "getbestblockhash", json!([])).unwrap(), antes);

        // Sin ella, mina y los id que devuelve están en la cadena.
        n.mempool.lock().clear();
        let ids = call(&n, "generatetoaddress", json!([2, a])).unwrap();
        for (i, id) in ids.as_array().unwrap().iter().enumerate() {
            let h = json!([111 + i]);
            assert_eq!(call(&n, "getblockhash", h).unwrap(), *id);
        }
        assert_eq!(n.chain.lock().height(), 112);
    }

    /// `headers` es la altura del mejor encabezado, no cuántos hay (antes daba altura + 1).
    #[tokio::test]
    async fn getblockchaininfo_headers_es_la_altura_del_mejor_encabezado() {
        let (n, _) = node(0, false);
        let v = call(&n, "getblockchaininfo", json!([])).unwrap();
        assert_eq!(
            (v["blocks"].clone(), v["headers"].clone()),
            (json!(0), json!(0))
        );

        let (n, _) = node(5, false);
        let v = call(&n, "getblockchaininfo", json!([])).unwrap();
        assert_eq!(
            (v["blocks"].clone(), v["headers"].clone()),
            (json!(5), json!(5))
        );

        // Un encabezado sin su bloque: `headers` va uno por delante de `blocks`.
        let now = unix_now();
        let b6 = {
            let c = n.chain.lock();
            c.mine_regtest_block_with(commitment(&keys()), Vec::new(), now)
                .unwrap()
        };
        n.chain.lock().accept_header(&b6.header, None, now).unwrap();
        let v = call(&n, "getblockchaininfo", json!([])).unwrap();
        assert_eq!(
            (v["blocks"].clone(), v["headers"].clone()),
            (json!(5), json!(6))
        );

        // Una rama más corta (encabezado sobre el bloque 3) no cambia el mejor encabezado,
        // aunque ahora haya 7 encabezados además del génesis.
        // Se toma el encabezado del bloque 4 (padre: el 3), se cambia la hora y se vuelve a
        // buscar el nonce: otro encabezado válido sobre el bloque 3.
        let mut corta = {
            let c = n.chain.lock();
            let id = c.hash_at(4).unwrap();
            c.index().get(&id).unwrap().header.clone()
        };
        corta.time += 1;
        let target = quantic_consensus::pow::target_from_bits(corta.bits).unwrap();
        while !quantic_consensus::pow::meets_target(
            &quantic_crypto::hash::sha256d(&corta.to_bytes()),
            target,
        ) {
            corta.nonce += 1;
        }
        n.chain.lock().accept_header(&corta, None, now).unwrap();
        assert_eq!(n.chain.lock().index().len(), 8);
        let v = call(&n, "getblockchaininfo", json!([])).unwrap();
        assert_eq!(
            (v["blocks"].clone(), v["headers"].clone()),
            (json!(5), json!(6))
        );
    }

    #[tokio::test]
    async fn getblock_en_tres_verbosidades() {
        let (n, cbs) = node(5, false);
        let id = n.chain.lock().hash_at(3).unwrap().to_string();
        let raw = call(&n, "getblock", json!([id, 0])).unwrap();
        let bytes = hex::decode(raw.as_str().unwrap()).unwrap();
        let b = Block::decode(&mut quantic_primitives::encode::Reader::new(&bytes)).unwrap();
        assert_eq!(ids::block_id(&b.header).to_string(), id);
        let v = call(&n, "getblock", json!([id])).unwrap();
        assert_eq!(v["height"], 3);
        assert_eq!(v["confirmations"], 3);
        assert_eq!(v["ntx"], 1);
        assert_eq!(v["tx"][0], ids::txid(&cbs[2]).to_string());
        assert_eq!(v["size"], bytes.len());
        assert!(v["nextblockhash"].is_string());
        let v = call(&n, "getblock", json!([id, 2])).unwrap();
        assert_eq!(v["tx"][0]["vin"][0]["coinbase"], true);
        assert_eq!(v["tx"][0]["vout"][0]["value"], cbs[2].outputs[0].value.0);
        // La punta no tiene siguiente.
        let tip = n.chain.lock().tip().unwrap().id.to_string();
        assert!(call(&n, "getblock", json!([tip])).unwrap()["nextblockhash"].is_null());
        assert!(err(call(&n, "getblock", json!([tip, 3]))).contains("verbosidad"));
        let nadie = Hash48([7; 48]).to_string();
        assert!(err(call(&n, "getblock", json!([nadie]))).contains("desconocido"));
    }

    #[tokio::test]
    async fn getrawtransaction_mempool_bloque_y_sin_indice() {
        let (n, cbs) = node(110, false);
        // Confirmada: con el id del bloque sí; sin él, explica por qué no.
        let txid = ids::txid(&cbs[0]).to_string();
        let b1 = n.chain.lock().hash_at(1).unwrap().to_string();
        let hex_tx = call(&n, "getrawtransaction", json!([txid, false, b1])).unwrap();
        assert_eq!(hex_tx, json!(hex::encode(cbs[0].to_bytes())));
        let v = call(&n, "getrawtransaction", json!([txid, 1, b1])).unwrap();
        assert_eq!(v["blockhash"], b1);
        assert_eq!(v["confirmations"], 110);
        assert!(err(call(&n, "getrawtransaction", json!([txid]))).contains("tercer parámetro"));
        let b2 = n.chain.lock().hash_at(2).unwrap().to_string();
        assert!(err(call(&n, "getrawtransaction", json!([txid, 0, b2]))).contains("no está"));
        // En la mempool.
        let tx = spend(&n, &cbs[0]);
        let id = ids::txid(&tx);
        {
            let c = n.chain.lock();
            n.mempool
                .lock()
                .accept(tx.clone(), c.state(), &quantic_node::pool::accept_ctx(&c))
                .unwrap();
        }
        let v = call(&n, "getrawtransaction", json!([id.to_string(), true])).unwrap();
        assert_eq!(v["in_mempool"], true);
        assert_eq!(v["vin"][0]["txid"], txid);
        assert_eq!(v["hex"], json!(hex::encode(tx.to_bytes())));
        // getrawmempool y gettxout ven el gasto.
        assert_eq!(
            call(&n, "getrawmempool", json!([])).unwrap(),
            json!([id.to_string()])
        );
        let m = call(&n, "getrawmempool", json!([true])).unwrap();
        assert!(m[id.to_string()]["fee"].as_u64().unwrap() > 0);
        assert!(call(&n, "gettxout", json!([txid, 0])).unwrap().is_null());
        let o = call(&n, "gettxout", json!([txid, 0, false])).unwrap();
        assert_eq!(o["value"], cbs[0].outputs[0].value.0);
        assert_eq!(o["coinbase"], true);
        assert_eq!(o["confirmations"], 110);
        assert!(call(&n, "gettxout", json!([txid, 1])).unwrap().is_null());
    }

    #[tokio::test]
    async fn bloque_podado_lo_dice_y_pruneblockchain_solo_en_modo_poda() {
        let (n, _) = node(MIN_BLOCKS_TO_KEEP + 10, true);
        let viejo = n.chain.lock().hash_at(5).unwrap().to_string();
        assert_eq!(call(&n, "pruneblockchain", json!([1_000_000])).unwrap(), 10);
        assert!(err(call(&n, "getblock", json!([viejo]))).contains("podado"));
        let info = call(&n, "getblockchaininfo", json!([])).unwrap();
        assert_eq!(info["pruned"], true);
        assert_eq!(info["pruneheight"], 10);
        let (archivo, _) = node(3, false);
        assert!(err(call(&archivo, "pruneblockchain", json!([1]))).contains("modo poda"));
    }
}
