//! La cadena (M0-1): índice de bloques + estado UTXO + elección de la mejor cadena.
//!
//! `activate_best_chain` pasa por [`reorg::choose`] en cada cambio de rama, así que valen las
//! tres defensas de consenso: límite de 20 bloques (más allá, modo seguro), doble trabajo
//! para ramas que aparecieron tarde (minadas en secreto) y checkpoints. Un bloque inválido
//! queda marcado `FAILED` y todos sus descendientes `FAILED_CHILD`.
use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use quantic_consensus::{
    BlockError, ChainParams,
    blocksize::block_bytes,
    blocksize::limits,
    checkpoint::{self, Checkpoint},
    emission::subsidy,
    fees::{MIN_BASE_FEE, base_fee_target, next_base_fee},
    genesis::genesis,
    pow::{AsertAnchor, INVALID_BITS, block_work, meets_target, next_bits, target_from_bits},
    reorg::{Branch, ForkDecision, choose},
    validation::{BlockContext, check_block, check_header, check_pow, connect_block},
};
use quantic_crypto::{hash::sha256d, ids};
use quantic_primitives::{
    Amount, AuxPow, Block, BlockHeader, Decodable, Encodable, Hash48, OutPoint, Transaction, TxIn,
    TxOut, Witness,
    encode::{DecodeError, Reader},
};
use quantic_storage::{Column, KvStore, Op, StorageError};
use ruint::aliases::U256;
use thiserror::Error;
use tracing::{info, warn};

use crate::{
    ChainState, ChainStateError,
    index::{BlockIndex, BlockIndexEntry, status},
    indices::{self, Indices, META_ADDRINDEX, META_TXINDEX},
};

/// Tope de ids en un localizador (igual que `MAX_LOCATOR` de la red).
pub const MAX_LOCATOR: usize = 101;

const META_SAFE_MODE: &[u8] = b"safe_mode";
const META_PRUNE_HEIGHT: &[u8] = b"prune_height";
/// Bytes mágicos de la red dueña de la base. Se guardan al abrir por primera vez, haya o no
/// génesis: sin esto, una base de testnet abierta como mainnet antes del génesis no se notaría.
const META_NETWORK: &[u8] = b"network";
/// Bloques que la poda nunca borra: 2 días a 120 s. Mucho más que la reorganización máxima
/// (20), así que siempre se puede deshacer lo que el consenso permite deshacer.
pub const MIN_BLOCKS_TO_KEEP: u64 = 1_440;

/// Errores.
#[derive(Debug, Error)]
pub enum ChainError {
    /// Estado o almacenamiento.
    #[error(transparent)]
    State(#[from] ChainStateError),
    /// Bloque o encabezado inválido.
    #[error("inválido: {0}")]
    Invalid(#[from] BlockError),
    /// Padre desconocido.
    #[error("padre desconocido")]
    Orphan,
    /// Ya se sabe inválido.
    #[error("bloque ya marcado inválido")]
    KnownInvalid,
    /// Desciende de un bloque inválido.
    #[error("desciende de un bloque inválido")]
    FailedAncestor,
    /// Contradice un checkpoint vigente.
    #[error("contradice un checkpoint")]
    Checkpoint,
    /// La red todavía no tiene génesis (mainnet y testnet: SUPUESTO S4).
    #[error("la red no tiene génesis todavía")]
    NoGenesis,
    /// La base de datos es de otra red.
    #[error("el génesis guardado no es el de esta red")]
    WrongGenesis,
    /// La base de datos está marcada como de otra red (bytes mágicos guardados).
    #[error("la base de datos es de otra red (bytes mágicos {0:02x?})")]
    WrongNetwork([u8; 4]),
    /// Operación solo para regtest.
    #[error("solo en regtest")]
    RegtestOnly,
    /// Índices opcionales (`txindex`, `addrindex`) y poda no conviven.
    #[error("índices: {0}")]
    Index(String),
}

impl From<StorageError> for ChainError {
    fn from(e: StorageError) -> Self {
        Self::State(ChainStateError::Storage(e))
    }
}

impl From<DecodeError> for ChainError {
    fn from(e: DecodeError) -> Self {
        Self::State(ChainStateError::Corrupt(e))
    }
}

/// Modo seguro: hay una rama válida con más trabajo que diverge más de lo permitido.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafeMode {
    /// Altura del ancestro común.
    pub fork_height: u64,
    /// Punta de la rama que no se siguió.
    pub candidate: Hash48,
    /// Bloques de la cadena activa que habría que deshacer.
    pub depth: u64,
}

impl SafeMode {
    fn to_bytes(&self) -> Vec<u8> {
        let mut v = Vec::new();
        self.fork_height.encode(&mut v);
        self.candidate.encode(&mut v);
        self.depth.encode(&mut v);
        v
    }
    fn from_bytes(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(b);
        Ok(Self {
            fork_height: u64::decode(&mut r)?,
            candidate: Hash48::decode(&mut r)?,
            depth: u64::decode(&mut r)?,
        })
    }
}

/// Resultado de una activación.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Activation {
    /// Bloques conectados.
    pub connected: u64,
    /// Bloques deshechos.
    pub disconnected: u64,
    /// Bloques que resultaron inválidos al conectarlos.
    pub failed: Vec<Hash48>,
}

/// Estado de una punta (para `getchaintips`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TipStatus {
    /// Punta de la cadena activa.
    Active,
    /// Rama con todos los datos, no activa.
    ValidFork,
    /// Encabezados válidos, faltan datos.
    HeadersOnly,
    /// Inválida.
    Invalid,
}

/// Una punta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainTip {
    /// Id.
    pub id: Hash48,
    /// Altura.
    pub height: u64,
    /// Bloques desde la cadena activa.
    pub branch_len: u64,
    /// Estado.
    pub status: TipStatus,
}

/// Contexto derivado de la cadena para validar un hijo de `parent`.
struct Derived {
    height: u64,
    mtp: u64,
    bits: u32,
    base_fee: u64,
    size_limits: (u64, u64),
}

/// Trabajo de un encabezado (0 si los bits son inválidos; esos no pasan `check_header`).
pub fn header_work(h: &BlockHeader) -> U256 {
    target_from_bits(h.bits).map_or(U256::ZERO, block_work)
}

/// La cadena.
pub struct Chain {
    params: ChainParams,
    store: Arc<dyn KvStore>,
    state: ChainState,
    index: BlockIndex,
    candidates: HashSet<Hash48>,
    checkpoints: BTreeMap<u64, Hash48>,
    safe_mode: Option<SafeMode>,
    best_header: Option<Hash48>,
    events: Vec<ChainEvent>,
    events_overflow: bool,
}

/// Cambio de la cadena activa, para quien mantiene la mempool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainEvent {
    /// Bloque conectado a la punta.
    Connected(Hash48),
    /// Bloque deshecho de la punta.
    Disconnected(Hash48),
}

/// Eventos guardados sin que nadie los recoja (descarga inicial): pasado esto se descartan y
/// [`Chain::take_events`] avisa que hubo desborde.
const MAX_EVENTS: usize = 10_000;

fn block_vbytes(b: &Block) -> u64 {
    b.txs.iter().map(|t| t.vsize() as u64).sum()
}

impl Chain {
    /// Abre (o crea, con el génesis de la red) la cadena sobre `store`.
    pub fn open(store: Arc<dyn KvStore>, params: ChainParams) -> Result<Self, ChainError> {
        // La marca de red va antes que nada: una base de otra red no se lee ni se toca.
        let stored_network = store.get(Column::Meta, META_NETWORK)?;
        if let Some(m) = &stored_network
            && m.as_slice() != params.magic.as_slice()
        {
            let mut found = [0u8; 4];
            let n = m.len().min(4);
            found[..n].copy_from_slice(&m[..n]);
            return Err(ChainError::WrongNetwork(found));
        }
        let mut state = ChainState::new(store.clone());
        state.load_watch()?;
        let mut c = Self {
            params,
            store: store.clone(),
            state,
            index: BlockIndex::new(),
            candidates: HashSet::new(),
            checkpoints: BTreeMap::new(),
            safe_mode: None,
            best_header: None,
            events: Vec::new(),
            events_overflow: false,
        };
        let mut raw = Vec::new();
        store.for_each(Column::Headers, &mut |k, v| {
            raw.push((k.to_vec(), v.to_vec()));
            true
        })?;
        let mut entries = Vec::with_capacity(raw.len());
        for (k, v) in raw {
            let id: [u8; 48] = k
                .as_slice()
                .try_into()
                .map_err(|_| DecodeError::UnexpectedEof)?;
            entries.push(BlockIndexEntry::from_bytes(Hash48(id), &v)?);
        }
        entries.sort_by_key(|e| (e.height, e.first_seen));
        for e in entries {
            let w = header_work(&e.header);
            c.index.insert(e, w);
        }
        let g = genesis(&c.params);
        match (&g, c.index.is_empty()) {
            (Some(g), true) => c.init_genesis(g)?,
            (Some(g), false) => {
                let gid = ids::block_id(&g.header);
                let ok = c.index.get(&gid).is_some_and(|e| e.height == 0);
                if !ok {
                    return Err(ChainError::WrongGenesis);
                }
            }
            // Sin génesis definido no puede haber datos: la base es de otra red.
            (None, false) => return Err(ChainError::WrongGenesis),
            (None, true) => {}
        }
        // Datos de cadena completos, en orden de altura.
        let mut by_height: Vec<(u64, Hash48)> = c.index.iter().map(|e| (e.height, e.id)).collect();
        by_height.sort();
        for (_, id) in by_height {
            c.refresh_chain_data(&id);
        }
        if let Some((tip, _)) = c.state.tip()?
            && !c.index.set_tip(&tip)
        {
            return Err(ChainError::WrongGenesis);
        }
        // Base nueva, o de antes de la marca que ya pasó la comprobación del génesis.
        if stored_network.is_none() {
            store.write(vec![Op::Put(
                Column::Meta,
                META_NETWORK.to_vec(),
                c.params.magic.to_vec(),
            )])?;
        }
        if let Some(b) = store.get(Column::Meta, META_SAFE_MODE)? {
            c.safe_mode = Some(SafeMode::from_bytes(&b)?);
        }
        let mut cps = Vec::new();
        store.for_each(Column::Checkpoints, &mut |k, v| {
            cps.push((k.to_vec(), v.to_vec()));
            true
        })?;
        for (k, v) in cps {
            let Ok(h) = <[u8; 8]>::try_from(k.as_slice()) else {
                continue;
            };
            // Solo el id (formato viejo) o el checkpoint firmado entero.
            let id = match <[u8; 48]>::try_from(v.as_slice()) {
                Ok(id) => Hash48(id),
                Err(_) => match Checkpoint::from_bytes(&v) {
                    Ok(cp) => cp.block_id,
                    Err(_) => continue,
                },
            };
            c.checkpoints.insert(u64::from_be_bytes(h), id);
        }
        c.recompute_best_header();
        let tip_work = c.index.tip().map(|e| e.chainwork).unwrap_or_default();
        c.candidates = c
            .index
            .iter()
            .filter(|e| e.chain_data && !e.failed() && e.chainwork > tip_work)
            .map(|e| e.id)
            .collect();
        Ok(c)
    }

    fn init_genesis(&mut self, g: &Block) -> Result<(), ChainError> {
        let id = ids::block_id(&g.header);
        let mut e = BlockIndexEntry::new(id, g.header.clone(), 0);
        e.status = status::VALID_HEADER | status::HAVE_DATA | status::CONNECTED;
        e.size = block_bytes(g);
        e.vbytes = block_vbytes(g);
        e.base_fee = MIN_BASE_FEE;
        self.store.write(vec![
            Op::Put(Column::Blocks, id.0.to_vec(), g.to_bytes()),
            Op::Put(Column::Headers, id.0.to_vec(), e.to_bytes()),
        ])?;
        self.index.insert(e, header_work(&g.header));
        self.state.set_genesis(&id)?;
        self.index.set_tip(&id);
        info!(%id, "génesis creado (regtest)");
        Ok(())
    }

    fn recompute_best_header(&mut self) {
        self.best_header = self
            .index
            .iter()
            .filter(|e| !e.failed())
            .max_by(|a, b| a.chainwork.cmp(&b.chainwork).then(b.seq.cmp(&a.seq)))
            .map(|e| e.id);
    }

    /// Encabezado válido con más trabajo (puede no tener datos todavía).
    pub fn best_header(&self) -> Option<&BlockIndexEntry> {
        self.best_header.and_then(|id| self.index.get(&id))
    }

    /// ¿Descarga inicial? (punta con menos trabajo que `min_chainwork` o de hace más de 24 h)
    pub fn is_ibd(&self, now: u64) -> bool {
        self.tip().is_none_or(|t| {
            t.chainwork < self.params.min_chainwork || t.header.time.saturating_add(86_400) < now
        })
    }

    /// Checkpoint vigente a esa altura, si hay.
    pub fn checkpoint_at(&self, height: u64) -> Option<Hash48> {
        let cp = self.checkpoints.get(&height)?;
        (self.height() < height.saturating_add(self.params.checkpoint_validity)).then_some(*cp)
    }

    /// AuxPoW guardada de un bloque.
    pub fn aux_pow(&self, id: &Hash48) -> Result<Option<AuxPow>, ChainError> {
        let Some(b) = self.store.get(Column::AuxPow, &id.0)? else {
            return Ok(None);
        };
        Ok(Some(AuxPow::decode(&mut Reader::new(&b))?))
    }

    /// Encabezados de la cadena activa que siguen al primer id del localizador que esté en
    /// ella (o al génesis). Como mucho `max` y unos `max_bytes` codificados.
    pub fn headers_after(
        &self,
        locator: &[Hash48],
        max: usize,
        max_bytes: usize,
    ) -> Result<Vec<(BlockHeader, Option<AuxPow>)>, ChainError> {
        let start = locator
            .iter()
            .find_map(|id| {
                self.index
                    .is_active(id)
                    .then(|| self.index.get(id))
                    .flatten()
            })
            .map_or(0, |e| e.height + 1);
        let mut out = Vec::new();
        let mut bytes = 0usize;
        let mut h = start;
        while out.len() < max {
            let Some(e) = self.index.active_at(h) else {
                break;
            };
            let aux = self.aux_pow(&e.id)?;
            bytes += e.header.to_bytes().len() + 1 + aux.as_ref().map_or(0, |a| a.to_bytes().len());
            if bytes > max_bytes && !out.is_empty() {
                break;
            }
            out.push((e.header.clone(), aux));
            h += 1;
        }
        Ok(out)
    }

    /// Parámetros.
    pub fn params(&self) -> &ChainParams {
        &self.params
    }

    /// Estado UTXO.
    pub fn state(&self) -> &ChainState {
        &self.state
    }

    /// Índice.
    pub fn index(&self) -> &BlockIndex {
        &self.index
    }

    /// Punta activa.
    pub fn tip(&self) -> Option<&BlockIndexEntry> {
        self.index.tip()
    }

    /// Altura de la punta (0 sin cadena).
    pub fn height(&self) -> u64 {
        self.index.height().unwrap_or(0)
    }

    /// Id en la cadena activa a la altura `h`.
    pub fn hash_at(&self, h: u64) -> Option<Hash48> {
        self.index.active_at(h).map(|e| e.id)
    }

    /// Entrada del índice.
    pub fn entry(&self, id: &Hash48) -> Option<&BlockIndexEntry> {
        self.index.get(id)
    }

    /// Localizador desde la punta activa.
    pub fn locator(&self) -> Vec<Hash48> {
        self.tip()
            .map(|t| self.index.locator(&t.id, MAX_LOCATOR))
            .unwrap_or_default()
    }

    /// Modo seguro vigente.
    pub fn safe_mode(&self) -> Option<&SafeMode> {
        self.safe_mode.as_ref()
    }

    /// Sale del modo seguro (decisión del operador o checkpoint nuevo).
    pub fn clear_safe_mode(&mut self) -> Result<(), ChainError> {
        self.safe_mode = None;
        self.store
            .write(vec![Op::Delete(Column::Meta, META_SAFE_MODE.to_vec())])?;
        Ok(())
    }

    /// Enciende o apaga `txindex` y `addrindex`. Uno que se enciende sin estar completo se
    /// reconstruye desde los bloques de la cadena activa y sus datos de deshacer (por eso un nodo
    /// podado no puede); uno que se apaga pierde su marca y se reconstruye al volver a
    /// encenderlo. Llamar después de [`Self::open`] y antes de conectar bloques.
    pub fn set_indices(&mut self, want: Indices) -> Result<(), ChainError> {
        if want.any() && self.prune_height()? > 0 {
            return Err(ChainError::Index(
                "la base está podada: txindex y addrindex necesitan todos los bloques. Use \
                 otra carpeta de datos sin prune_mb, o apague los índices"
                    .into(),
            ));
        }
        let mut need = Indices::default();
        for (on, meta, slot) in [
            (want.tx, META_TXINDEX, &mut need.tx),
            (want.addr, META_ADDRINDEX, &mut need.addr),
        ] {
            let built = self.store.get(Column::Meta, meta)?.is_some();
            if !on && built {
                self.store
                    .write(vec![Op::Delete(Column::Meta, meta.to_vec())])?;
            }
            *slot = on && !built;
        }
        if need.any() {
            self.rebuild_indices(need)?;
        }
        self.state.set_indices(want);
        Ok(())
    }

    /// Reconstruye desde cero los índices de `need`.
    fn rebuild_indices(&mut self, need: Indices) -> Result<(), ChainError> {
        const LOTE: usize = 20_000;
        for (on, col) in [(need.tx, Column::TxIndex), (need.addr, Column::AddrIndex)] {
            if !on {
                continue;
            }
            // Restos de un índice anterior (apagado, o una reconstrucción cortada).
            let mut keys = Vec::new();
            self.store.for_each(col, &mut |k, _| {
                keys.push(k.to_vec());
                true
            })?;
            for chunk in keys.chunks(LOTE) {
                self.store
                    .write(chunk.iter().map(|k| Op::Delete(col, k.clone())).collect())?;
            }
        }
        let tip = self.height();
        info!(
            ?need,
            altura = tip,
            "reconstruyendo índices desde los bloques"
        );
        let mut batch = Vec::new();
        for h in 1..=tip {
            let id = self
                .hash_at(h)
                .ok_or_else(|| ChainError::Index(format!("sin bloque activo en la altura {h}")))?;
            let b = self
                .block(&id)?
                .ok_or_else(|| ChainError::Index(format!("faltan los datos del bloque {h}")))?;
            let undo = self.state.undo_data(&id)?;
            let coins: Vec<(OutPoint, TxOut)> = crate::decode_undo(&undo)?
                .into_iter()
                .map(|(op, c)| (op, c.out))
                .collect();
            let spent = indices::spent_from_undo(&b, &coins);
            batch.extend(indices::block_ops(&b, &id, h, &spent, need, false));
            if batch.len() >= LOTE {
                self.store.write(std::mem::take(&mut batch))?;
            }
        }
        // La marca va al final: si se corta antes, la próxima vez se reconstruye otra vez.
        if need.tx {
            batch.push(Op::Put(Column::Meta, META_TXINDEX.to_vec(), vec![1]));
        }
        if need.addr {
            batch.push(Op::Put(Column::Meta, META_ADDRINDEX.to_vec(), vec![1]));
        }
        self.store.write(batch)?;
        Ok(())
    }

    /// Agrega `items` (compromiso, datos del nodo) a la cartera vigilada. Los que ya se vigilaban
    /// conservan sus datos. Con `rescan_from`, recorre los bloques activos desde esa altura para
    /// encontrar los movimientos de los nuevos; si falta alguno de esos bloques (poda), falla
    /// sin agregar nada. Sin reescaneo, se vigilan desde el próximo bloque. Devuelve cuántos
    /// son nuevos.
    pub fn watch_import(
        &mut self,
        items: Vec<(Hash48, Vec<u8>)>,
        rescan_from: Option<u64>,
    ) -> Result<usize, ChainError> {
        const LOTE: usize = 20_000;
        let mut nuevos: Vec<(Hash48, Vec<u8>)> = Vec::new();
        let mut set = HashSet::new();
        for (c, v) in items {
            if !self.state.watched().contains(&c) && set.insert(c) {
                nuevos.push((c, v));
            }
        }
        if nuevos.is_empty() {
            return Ok(0);
        }
        let tip = self.height();
        let desde = rescan_from.map(|h| h.max(1));
        // Con `addrindex` y desde el principio, los eventos son los del índice: se copian.
        let copiar = desde == Some(1) && self.state.indices().addr;
        let mut ids = Vec::new();
        if let Some(desde) = desde.filter(|_| !copiar) {
            for h in desde..=tip {
                let id = self.hash_at(h).ok_or_else(|| {
                    ChainError::Index(format!("sin bloque activo en la altura {h}"))
                })?;
                if !self
                    .entry(&id)
                    .is_some_and(|e| e.has(status::HAVE_DATA) && !e.has(status::PRUNED))
                {
                    return Err(ChainError::Index(format!(
                        "no se puede reescanear: falta el bloque {h} (¿poda?); importe sin \
                         reescanear o reescanee desde una altura posterior"
                    )));
                }
                ids.push((h, id));
            }
        }
        // Restos de una importación cortada de estos mismos compromisos.
        let mut viejos = Vec::new();
        for c in &set {
            quantic_storage::for_each_prefix(
                self.store.as_ref(),
                Column::Wallet,
                &crate::vigilada::event_prefix(c),
                &mut |k, _| {
                    viejos.push(Op::Delete(Column::Wallet, k.to_vec()));
                    true
                },
            )?;
        }
        for chunk in viejos.chunks(LOTE) {
            self.store.write(chunk.to_vec())?;
        }
        let mut batch = Vec::new();
        if copiar {
            for c in &set {
                quantic_storage::for_each_prefix(
                    self.store.as_ref(),
                    Column::AddrIndex,
                    &c.0,
                    &mut |k, v| {
                        batch.push(Op::Put(
                            Column::Wallet,
                            [&[crate::vigilada::EVENT][..], k].concat(),
                            v.to_vec(),
                        ));
                        true
                    },
                )?;
                if batch.len() >= LOTE {
                    self.store.write(std::mem::take(&mut batch))?;
                }
            }
        }
        for (h, id) in ids {
            let b = self
                .block(&id)?
                .ok_or_else(|| ChainError::Index(format!("faltan los datos del bloque {h}")))?;
            let undo = self.state.undo_data(&id)?;
            let coins: Vec<(OutPoint, TxOut)> = crate::decode_undo(&undo)?
                .into_iter()
                .map(|(op, c)| (op, c.out))
                .collect();
            let spent = indices::spent_from_undo(&b, &coins);
            batch.extend(crate::vigilada::block_ops(
                crate::vigilada::entries(&b, h, &spent, &set),
                false,
            ));
            if batch.len() >= LOTE {
                self.store.write(std::mem::take(&mut batch))?;
            }
        }
        // Los datos van al final: si se corta antes, la dirección no quedó vigilada y la próxima
        // importación borra los restos y vuelve a escanear.
        let n = nuevos.len();
        for (c, v) in nuevos {
            batch.push(Op::Put(Column::Wallet, crate::vigilada::meta_key(&c), v));
        }
        self.store.write(batch)?;
        self.state.add_watch(set);
        Ok(n)
    }

    /// Altura más alta podada (0 = nunca se podó: nodo archivo).
    pub fn prune_height(&self) -> Result<u64, ChainError> {
        Ok(self
            .store
            .get(Column::Meta, META_PRUNE_HEIGHT)?
            .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
            .map_or(0, u64::from_le_bytes))
    }

    /// Bytes de bloques guardados (sin contar los podados).
    pub fn stored_block_bytes(&self) -> u64 {
        self.index
            .iter()
            .filter(|e| e.has(status::HAVE_DATA) && !e.has(status::PRUNED))
            .map(|e| e.size)
            .sum()
    }

    /// Altura más alta que se puede podar ahora: la punta menos [`MIN_BLOCKS_TO_KEEP`].
    pub fn max_prunable_height(&self) -> u64 {
        self.height().saturating_sub(MIN_BLOCKS_TO_KEEP)
    }

    /// Poda hasta que los bloques guardados ocupen ≤ `target` bytes, del más viejo al más
    /// nuevo y nunca por encima de [`Self::max_prunable_height`]. Devuelve cuántos borró.
    pub fn prune_to_size(&mut self, target: u64) -> Result<usize, ChainError> {
        let mut bytes = self.stored_block_bytes();
        if bytes <= target {
            return Ok(0);
        }
        let mut list = self.prunable(self.max_prunable_height());
        list.retain(|(_, _, size)| {
            if bytes <= target {
                return false;
            }
            bytes = bytes.saturating_sub(*size);
            true
        });
        self.prune_list(list)
    }

    /// Poda todo hasta `height` (como mucho [`Self::max_prunable_height`]). Devuelve cuántos
    /// bloques borró.
    pub fn prune_up_to(&mut self, height: u64) -> Result<usize, ChainError> {
        let list = self.prunable(height.min(self.max_prunable_height()));
        self.prune_list(list)
    }

    /// Bloques con datos hasta `limit` (sin el génesis), del más viejo al más nuevo.
    fn prunable(&self, limit: u64) -> Vec<(u64, Hash48, u64)> {
        let mut v: Vec<(u64, Hash48, u64)> = self
            .index
            .iter()
            .filter(|e| {
                e.height > 0
                    && e.height <= limit
                    && e.has(status::HAVE_DATA)
                    && !e.has(status::PRUNED)
            })
            .map(|e| (e.height, e.id, e.size))
            .collect();
        v.sort_unstable_by_key(|(h, id, _)| (*h, *id));
        v
    }

    fn prune_list(&mut self, list: Vec<(u64, Hash48, u64)>) -> Result<usize, ChainError> {
        if self.state.indices().any() {
            return Err(ChainError::Index(
                "con txindex o addrindex no se poda: necesitan todos los bloques".into(),
            ));
        }
        let Some(top) = list.iter().map(|(h, _, _)| *h).max() else {
            return Ok(0);
        };
        let top = top.max(self.prune_height()?);
        let mut batch = Vec::with_capacity(list.len() * 4 + 1);
        for (_, id, _) in &list {
            batch.push(Op::Delete(Column::Blocks, id.0.to_vec()));
            batch.push(Op::Delete(Column::Undo, id.0.to_vec()));
            batch.push(Op::Delete(Column::Undo, crate::undo_commits_key(id)));
            if let Some(e) = self.index.get_mut(id) {
                e.status |= status::PRUNED;
                batch.push(Op::Put(Column::Headers, id.0.to_vec(), e.to_bytes()));
            }
        }
        batch.push(Op::Put(
            Column::Meta,
            META_PRUNE_HEIGHT.to_vec(),
            top.to_le_bytes().to_vec(),
        ));
        self.store.write(batch)?;
        Ok(list.len())
    }

    /// Bloque completo, si lo tenemos.
    pub fn block(&self, id: &Hash48) -> Result<Option<Block>, ChainError> {
        let Some(b) = self.store.get(Column::Blocks, &id.0)? else {
            return Ok(None);
        };
        Ok(Some(Block::decode(&mut Reader::new(&b))?))
    }

    fn persist(&self, id: &Hash48) -> Result<(), ChainError> {
        if let Some(e) = self.index.get(id) {
            self.store
                .write(vec![Op::Put(Column::Headers, id.0.to_vec(), e.to_bytes())])?;
        }
        Ok(())
    }

    /// Contexto para validar un hijo de `parent`.
    /// Ancla de ASERT vista desde `parent`: el génesis y, si `parent` ya pasó la altura de la
    /// transición, la hora del bloque `asert_launch_height − 1` y los `bits` del bloque
    /// `asert_launch_height` de **su** rama. `None` si falta el génesis en el índice.
    fn asert_anchor(&self, parent: &BlockIndexEntry) -> Option<AsertAnchor> {
        let g = self.index.ancestor(&parent.id, 0)?;
        let mut a = AsertAnchor::new(g.header.time, g.header.bits);
        let h = self.params.asert_launch_height;
        if h > 0 && parent.height >= h {
            for height in [h - 1, h] {
                if let Some(e) = self.index.ancestor(&parent.id, height) {
                    a.observe(&self.params, e.height, e.header.time, e.header.bits);
                }
            }
        }
        Some(a)
    }

    fn derive(&self, parent: &BlockIndexEntry) -> Derived {
        let mut times = Vec::with_capacity(11);
        let mut sizes = Vec::with_capacity(self.params.block_median_window);
        let mut cur = Some(parent);
        let mut n = 0usize;
        while let Some(e) = cur {
            if times.len() < 11 {
                times.push(e.header.time);
            }
            sizes.push(e.size);
            n += 1;
            if n >= self.params.block_median_window || e.height == 0 {
                break;
            }
            cur = self.index.get(&e.header.prev_block);
        }
        times.sort_unstable();
        let mtp = times.get(times.len() / 2).copied().unwrap_or(0);
        let bits = self.asert_anchor(parent).map_or(INVALID_BITS, |a| {
            next_bits(&self.params, &a, parent.height, parent.header.time).unwrap_or(INVALID_BITS)
        });
        let size_limits = limits(&sizes, &self.params);
        let base_fee = if parent.height == 0 {
            MIN_BASE_FEE
        } else {
            // C10: bytes del padre contra la mitad del límite duro vigente (bytes, no vbytes).
            next_base_fee(parent.base_fee, parent.size, base_fee_target(size_limits.0))
        };
        Derived {
            height: parent.height + 1,
            mtp,
            bits,
            base_fee,
            size_limits,
        }
    }

    fn block_ctx<'a>(&'a self, d: &Derived, now: u64) -> BlockContext<'a> {
        BlockContext {
            params: &self.params,
            height: d.height,
            median_time_past: d.mtp,
            now,
            expected_bits: d.bits,
            base_fee: d.base_fee,
            size_limits: d.size_limits,
            emergency: self
                .params
                .emergency_from_height
                .is_some_and(|h| d.height >= h),
            commits: Some(&self.state),
            mtp: Some(&self.index),
        }
    }

    /// ¿Contradice algún checkpoint vigente un bloque `id` a `height` con padre `prev`?
    fn conflicts_checkpoint(&self, prev: &Hash48, height: u64, id: &Hash48) -> bool {
        let tip = self.height();
        self.checkpoints.range(..=height).any(|(h, cid)| {
            if tip >= h.saturating_add(self.params.checkpoint_validity) {
                return false; // caducado
            }
            if *h == height {
                id != cid
            } else {
                self.index.ancestor(prev, *h).map(|a| a.id) != Some(*cid)
            }
        })
    }

    /// Acepta un encabezado: padre conocido y válido, checkpoints, dificultad, tiempo y PoW
    /// (directa o fusionada). No necesita el cuerpo del bloque.
    pub fn accept_header(
        &mut self,
        header: &BlockHeader,
        aux: Option<&AuxPow>,
        now: u64,
    ) -> Result<Hash48, ChainError> {
        if self.index.is_empty() {
            return Err(ChainError::NoGenesis);
        }
        let id = ids::block_id(header);
        if let Some(e) = self.index.get(&id) {
            return if e.failed() {
                Err(ChainError::KnownInvalid)
            } else {
                Ok(id)
            };
        }
        let parent = self
            .index
            .get(&header.prev_block)
            .ok_or(ChainError::Orphan)?;
        if parent.failed() {
            return Err(ChainError::FailedAncestor);
        }
        let height = parent.height + 1;
        if self.conflicts_checkpoint(&header.prev_block, height, &id) {
            return Err(ChainError::Checkpoint);
        }
        let d = self.derive(parent);
        let probe = Block {
            header: header.clone(),
            aux_pow: aux.cloned(),
            txs: Vec::new(),
        };
        check_header(&probe, &self.block_ctx(&d, now))?;
        let mut e = BlockIndexEntry::new(id, header.clone(), height);
        e.status = status::VALID_HEADER;
        e.first_seen = now;
        self.index.insert(e, header_work(header));
        let mut batch = Vec::new();
        if let Some(e) = self.index.get(&id) {
            batch.push(Op::Put(Column::Headers, id.0.to_vec(), e.to_bytes()));
            let better = self.best_header().is_none_or(|b| e.chainwork > b.chainwork);
            if better {
                self.best_header = Some(id);
            }
        }
        if let Some(a) = aux {
            batch.push(Op::Put(Column::AuxPow, id.0.to_vec(), a.to_bytes()));
        }
        self.store.write(batch)?;
        Ok(id)
    }

    /// Acepta un bloque completo (lo guarda; no lo conecta). Un fallo en datos que el id no
    /// compromete ([`BlockError::is_uncommitted`]: raíces, testigo de la coinbase, AuxPoW) no marca
    /// el encabezado como inválido: el cuerpo pudo venir alterado de un par.
    pub fn accept_block(&mut self, block: &Block, now: u64) -> Result<Hash48, ChainError> {
        let id = self.accept_header(&block.header, block.aux_pow.as_ref(), now)?;
        let Some(e) = self.index.get(&id) else {
            return Err(ChainError::Orphan);
        };
        if e.has(status::HAVE_DATA) {
            return Ok(id);
        }
        let Some(parent) = self.index.get(&block.header.prev_block) else {
            return Err(ChainError::Orphan);
        };
        // Con el encabezado ya conocido, `accept_header` no miró la AuxPoW de este bloque.
        check_pow(block, &self.params)?;
        let d = self.derive(parent);
        match check_block(block, &self.block_ctx(&d, now)) {
            Ok(()) => {}
            Err(err) if err.is_uncommitted() => return Err(err.into()),
            Err(err) => {
                self.mark_failed(&id)?;
                return Err(err.into());
            }
        }
        let bytes = block.to_bytes();
        if let Some(e) = self.index.get_mut(&id) {
            e.status |= status::HAVE_DATA;
            e.size = block_bytes(block);
            e.vbytes = block_vbytes(block);
        }
        let e = self.index.get(&id).map(BlockIndexEntry::to_bytes);
        let mut batch = vec![Op::Put(Column::Blocks, id.0.to_vec(), bytes)];
        if let Some(e) = e {
            batch.push(Op::Put(Column::Headers, id.0.to_vec(), e));
        }
        self.store.write(batch)?;
        self.propagate_chain_data(&id);
        Ok(id)
    }

    fn refresh_chain_data(&mut self, id: &Hash48) -> bool {
        let Some(e) = self.index.get(id) else {
            return false;
        };
        let parent_ok = e.height == 0
            || self
                .index
                .get(&e.header.prev_block)
                .is_some_and(|p| p.chain_data);
        let v = e.has(status::HAVE_DATA) && parent_ok;
        if let Some(e) = self.index.get_mut(id) {
            e.chain_data = v;
        }
        v
    }

    fn propagate_chain_data(&mut self, id: &Hash48) {
        let tip_work = self.tip().map(|t| t.chainwork).unwrap_or_default();
        let mut stack = vec![*id];
        while let Some(x) = stack.pop() {
            if !self.refresh_chain_data(&x) {
                continue;
            }
            if let Some(e) = self.index.get(&x)
                && !e.failed()
                && e.chainwork > tip_work
            {
                self.candidates.insert(x);
            }
            stack.extend_from_slice(self.index.children(&x));
        }
    }

    /// Recalcula las candidatas desde cero. Hace falta cuando la punta baja por un bloque
    /// inválido: una rama que antes tenía menos trabajo que la punta vieja puede ser ahora
    /// la mejor.
    fn rebuild_candidates(&mut self) {
        let tip_work = self.tip().map(|t| t.chainwork).unwrap_or_default();
        self.candidates = self
            .index
            .iter()
            .filter(|e| e.chain_data && !e.failed() && e.chainwork > tip_work)
            .map(|e| e.id)
            .collect();
    }

    fn mark_failed(&mut self, id: &Hash48) -> Result<(), ChainError> {
        if let Some(e) = self.index.get_mut(id) {
            e.status |= status::FAILED;
        }
        self.candidates.remove(id);
        self.persist(id)?;
        for d in self.index.descendants(id) {
            if let Some(e) = self.index.get_mut(&d) {
                e.status |= status::FAILED_CHILD;
            }
            self.candidates.remove(&d);
            self.persist(&d)?;
        }
        if self.best_header().is_none_or(BlockIndexEntry::failed) {
            self.recompute_best_header();
        }
        warn!(%id, "bloque marcado inválido (y sus descendientes)");
        Ok(())
    }

    fn disconnect_tip(&mut self) -> Result<(), ChainError> {
        let Some(tip) = self.index.tip().cloned() else {
            return Err(ChainError::NoGenesis);
        };
        if tip.height == 0 {
            return Err(ChainError::NoGenesis);
        }
        let block = self.block(&tip.id)?.ok_or(ChainError::Orphan)?;
        let parent = self
            .index
            .get(&tip.header.prev_block)
            .ok_or(ChainError::Orphan)?;
        self.state.undo_block(&block, (parent.id, parent.height))?;
        let pid = parent.id;
        self.index.set_tip(&pid);
        // La rama que se deja sigue siendo candidata (por si la nueva falla).
        self.candidates.insert(tip.id);
        self.push_event(ChainEvent::Disconnected(tip.id));
        Ok(())
    }

    fn push_event(&mut self, e: ChainEvent) {
        if self.events.len() >= MAX_EVENTS {
            self.events.clear();
            self.events_overflow = true;
        }
        self.events.push(e);
    }

    /// Bloques conectados y deshechos desde la última llamada, en orden. `true` si se
    /// perdieron eventos por desborde: hay que rehacer la mempool desde cero.
    pub fn take_events(&mut self) -> (Vec<ChainEvent>, bool) {
        let overflow = std::mem::take(&mut self.events_overflow);
        (std::mem::take(&mut self.events), overflow)
    }

    fn connect(&mut self, id: &Hash48, now: u64) -> Result<(), ChainError> {
        let e = self.index.get(id).cloned().ok_or(ChainError::Orphan)?;
        let parent = self
            .index
            .get(&e.header.prev_block)
            .ok_or(ChainError::Orphan)?;
        let d = self.derive(parent);
        let block = self.block(id)?.ok_or(ChainError::Orphan)?;
        let summary = {
            let ctx = self.block_ctx(&d, now);
            check_block(&block, &ctx)?;
            connect_block(&block, &self.state, &ctx)?
        };
        self.state.apply_block(&block, e.height, &summary)?;
        if let Some(x) = self.index.get_mut(id) {
            x.status |= status::CONNECTED;
            x.base_fee = d.base_fee;
        }
        self.persist(id)?;
        self.index.set_tip(id);
        self.push_event(ChainEvent::Connected(*id));
        Ok(())
    }

    fn enter_safe_mode(&mut self, sm: SafeMode) -> Result<(), ChainError> {
        if self.safe_mode.as_ref() != Some(&sm) {
            warn!(
                fork = sm.fork_height,
                depth = sm.depth,
                "MODO SEGURO: rama válida con más trabajo diverge más de lo permitido"
            );
            self.store.write(vec![Op::Put(
                Column::Meta,
                META_SAFE_MODE.to_vec(),
                sm.to_bytes(),
            )])?;
            self.safe_mode = Some(sm);
        }
        Ok(())
    }

    /// Lleva la cadena activa a la mejor punta permitida.
    pub fn activate_best_chain(&mut self, now: u64) -> Result<Activation, ChainError> {
        let mut out = Activation::default();
        loop {
            let Some(tip) = self.index.tip().cloned() else {
                return Err(ChainError::NoGenesis);
            };
            let mut cands: Vec<&BlockIndexEntry> = self
                .candidates
                .iter()
                .filter_map(|id| self.index.get(id))
                .filter(|e| e.chain_data && !e.failed() && e.chainwork > tip.chainwork)
                .collect();
            cands.sort_by(|a, b| b.chainwork.cmp(&a.chainwork).then(a.seq.cmp(&b.seq)));
            let mut chosen = None;
            let mut safe = None;
            for c in cands {
                let Some(fork) = self.index.find_fork(&tip.id, &c.id) else {
                    continue;
                };
                if fork.id == tip.id {
                    chosen = Some((c.id, fork.height));
                    break;
                }
                let first = |id: &Hash48| {
                    self.index
                        .ancestor(id, fork.height + 1)
                        .map_or(now, |a| a.first_seen)
                };
                let active = Branch {
                    work: tip.chainwork - fork.chainwork,
                    depth: tip.height - fork.height,
                    first_seen: first(&tip.id),
                };
                let cand = Branch {
                    work: c.chainwork - fork.chainwork,
                    depth: c.height - fork.height,
                    first_seen: first(&c.id),
                };
                match choose(&active, &cand, self.params.max_reorg_depth) {
                    ForkDecision::Reorg => {
                        chosen = Some((c.id, fork.height));
                        break;
                    }
                    ForkDecision::SafeMode => {
                        safe = Some(SafeMode {
                            fork_height: fork.height,
                            candidate: c.id,
                            depth: active.depth,
                        });
                        break;
                    }
                    ForkDecision::KeepActive => {}
                }
            }
            if let Some(sm) = safe {
                self.enter_safe_mode(sm)?;
                break;
            }
            let Some((target, fork_height)) = chosen else {
                break;
            };
            while self.height() > fork_height {
                self.disconnect_tip()?;
                out.disconnected += 1;
            }
            let path: Vec<Hash48> = (fork_height + 1
                ..=self.index.get(&target).map_or(0, |e| e.height))
                .filter_map(|h| self.index.ancestor(&target, h).map(|e| e.id))
                .collect();
            for id in path {
                match self.connect(&id, now) {
                    Ok(()) => out.connected += 1,
                    Err(ChainError::Invalid(e)) => {
                        warn!(%id, "no conecta: {e}");
                        self.mark_failed(&id)?;
                        out.failed.push(id);
                        self.rebuild_candidates();
                        break;
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        let tip_work = self.tip().map(|t| t.chainwork).unwrap_or_default();
        let idx = &self.index;
        self.candidates.retain(|id| {
            idx.get(id)
                .is_some_and(|e| !e.failed() && e.chainwork > tip_work)
        });
        Ok(out)
    }

    /// Acepta un bloque y activa la mejor cadena.
    pub fn process_block(&mut self, block: &Block, now: u64) -> Result<Activation, ChainError> {
        self.accept_block(block, now)?;
        self.activate_best_chain(now)
    }

    /// Agrega un checkpoint **verificado** (5 de 7 firmas dobles). Si la cadena activa lo
    /// contradice, se deshace hasta antes del bloque que no coincide, que queda inválido. Se
    /// guarda firmado, para poder pasarlo a otros nodos.
    pub fn add_checkpoint(&mut self, cp: &Checkpoint, now: u64) -> Result<bool, ChainError> {
        if !checkpoint::verify(cp, &self.params) {
            return Ok(false);
        }
        self.insert_checkpoint(cp.height, cp.block_id, cp.to_bytes(), now)?;
        Ok(true)
    }

    /// ¿Ya está este checkpoint?
    pub fn has_checkpoint(&self, height: u64, id: &Hash48) -> bool {
        self.checkpoints.get(&height) == Some(id)
    }

    /// ¿Contradice un checkpoint (`height`, `id`) a uno que ya está?
    pub fn contradicts_checkpoint(&self, height: u64, id: &Hash48) -> bool {
        self.checkpoints.get(&height).is_some_and(|c| c != id)
    }

    /// El checkpoint firmado vigente más alto, si se guardó firmado.
    pub fn latest_checkpoint(&self) -> Option<Checkpoint> {
        let (h, _) = self
            .checkpoints
            .iter()
            .rev()
            .find(|(h, _)| self.checkpoint_at(**h).is_some())?;
        let v = self
            .store
            .get(Column::Checkpoints, &h.to_be_bytes())
            .ok()??;
        Checkpoint::from_bytes(&v).ok()
    }

    /// Altura del checkpoint vigente más alto.
    pub fn latest_checkpoint_height(&self) -> Option<u64> {
        self.checkpoints
            .keys()
            .rev()
            .find(|h| self.checkpoint_at(**h).is_some())
            .copied()
    }

    fn insert_checkpoint(
        &mut self,
        height: u64,
        id: Hash48,
        raw: Vec<u8>,
        now: u64,
    ) -> Result<(), ChainError> {
        self.checkpoints.insert(height, id);
        self.store.write(vec![Op::Put(
            Column::Checkpoints,
            height.to_be_bytes().to_vec(),
            raw,
        )])?;
        // Toda rama conocida que lo contradice queda inválida.
        let bad: Vec<Hash48> = self
            .index
            .iter()
            .filter(|e| e.height == height && e.id != id && !e.failed())
            .map(|e| e.id)
            .collect();
        for b in bad {
            while self.index.is_active(&b) {
                self.disconnect_tip()?;
            }
            self.mark_failed(&b)?;
        }
        self.rebuild_candidates();
        self.activate_best_chain(now)?;
        Ok(())
    }

    /// Puntas de todas las ramas.
    pub fn chain_tips(&self) -> Vec<ChainTip> {
        let Some(tip) = self.tip() else {
            return Vec::new();
        };
        let mut out: Vec<ChainTip> = self
            .index
            .leaves()
            .into_iter()
            .map(|e| {
                let fork = self.index.find_fork(&tip.id, &e.id).map_or(0, |f| f.height);
                let status = if e.id == tip.id {
                    TipStatus::Active
                } else if e.failed() {
                    TipStatus::Invalid
                } else if e.chain_data {
                    TipStatus::ValidFork
                } else {
                    TipStatus::HeadersOnly
                };
                ChainTip {
                    id: e.id,
                    height: e.height,
                    branch_len: e.height - fork,
                    status,
                }
            })
            .collect();
        if !out.iter().any(|t| t.status == TipStatus::Active) {
            out.push(ChainTip {
                id: tip.id,
                height: tip.height,
                branch_len: 0,
                status: TipStatus::Active,
            });
        }
        out.sort_by_key(|t| std::cmp::Reverse(t.height));
        out
    }

    /// Arma y mina (CPU) un bloque sobre la punta, con solo la coinbase. **Solo regtest.**
    pub fn mine_regtest_block(&self, to: Hash48, now: u64) -> Result<Block, ChainError> {
        self.mine_regtest_block_with(to, Vec::new(), now)
    }

    /// Tarifa base (quanta/vbyte) que debe pagar el próximo bloque sobre la punta.
    pub fn next_block_base_fee(&self) -> Option<u64> {
        self.tip().map(|t| self.derive(t).base_fee)
    }

    /// Límites (duro, zona libre) en bytes del próximo bloque sobre la punta.
    pub fn next_block_size_limits(&self) -> Option<(u64, u64)> {
        self.tip().map(|t| self.derive(t).size_limits)
    }

    /// Como [`Self::mine_regtest_block`], con `txs` después de la coinbase (que cobra solo el
    /// subsidio). **Solo regtest.** No valida las tx: eso lo hace `process_block`.
    pub fn mine_regtest_block_with(
        &self,
        to: Hash48,
        txs: Vec<Transaction>,
        now: u64,
    ) -> Result<Block, ChainError> {
        if !self.params.pow_no_retarget {
            return Err(ChainError::RegtestOnly);
        }
        let mut b = self.block_template(to, txs, 0, now)?;
        let target = target_from_bits(b.header.bits).ok_or(BlockError::BadBits)?;
        while !meets_target(&sha256d(&b.header.to_bytes()), target) {
            b.header.nonce = b.header.nonce.checked_add(1).ok_or(BlockError::BadPow)?;
        }
        Ok(b)
    }

    /// Plantilla del próximo bloque sobre la punta, en cualquier red: coinbase que paga
    /// subsidio + `tips` a `to` (con la altura en `lock_time`), luego `txs`, raíces de Merkle
    /// calculadas, `bits` y hora válidos, nonce 0 y **sin** prueba de trabajo. Para minería
    /// fusionada (`getauxblock`). No valida las tx ni las propinas: eso lo hace
    /// `process_block`.
    pub fn block_template(
        &self,
        to: Hash48,
        txs: Vec<Transaction>,
        tips: u64,
        now: u64,
    ) -> Result<Block, ChainError> {
        let tip = self.tip().ok_or(ChainError::NoGenesis)?;
        let d = self.derive(tip);
        let coinbase = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint::NULL,
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut {
                value: Amount(subsidy(d.height).saturating_add(tips)),
                commitment: to,
                reveal: None,
            }],
            lock_time: u32::try_from(d.height).map_err(|_| ChainError::RegtestOnly)?,
            extensions: Vec::new(),
        };
        let mut b = Block {
            header: BlockHeader {
                version: 1,
                prev_block: tip.id,
                merkle_root: Hash48::ZERO,
                witness_root: Hash48::ZERO,
                time: now.max(d.mtp + 1),
                bits: d.bits,
                nonce: 0,
            },
            aux_pow: None,
            txs: std::iter::once(coinbase).chain(txs).collect(),
        };
        b.header.merkle_root = ids::tx_merkle_root(&b);
        b.header.witness_root = ids::witness_merkle_root(&b);
        Ok(b)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use quantic_storage::MemoryStore;

    use super::*;

    const T0: u64 = quantic_consensus::genesis::REGTEST_GENESIS_TIME;

    fn open() -> (Chain, Arc<dyn KvStore>) {
        let store: Arc<dyn KvStore> = Arc::new(MemoryStore::default());
        (
            Chain::open(store.clone(), ChainParams::regtest()).unwrap(),
            store,
        )
    }

    fn to(n: u8) -> Hash48 {
        Hash48([n; 48])
    }

    /// Mina un hijo de `parent` (cualquier rama) con hora `time`.
    fn child(c: &Chain, parent: &Hash48, time: u64, pay: u8, extra: u64) -> Block {
        let p = c.entry(parent).unwrap();
        let h = p.height + 1;
        let cb = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint::NULL,
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut {
                value: Amount(subsidy(h) + extra),
                commitment: to(pay),
                reveal: None,
            }],
            lock_time: h as u32,
            extensions: Vec::new(),
        };
        let mut b = Block {
            header: BlockHeader {
                version: 1,
                prev_block: *parent,
                merkle_root: Hash48::ZERO,
                witness_root: Hash48::ZERO,
                time,
                bits: c.params().pow_limit_bits,
                nonce: 0,
            },
            aux_pow: None,
            txs: vec![cb],
        };
        b.header.merkle_root = ids::tx_merkle_root(&b);
        b.header.witness_root = ids::witness_merkle_root(&b);
        let t = target_from_bits(b.header.bits).unwrap();
        while !meets_target(&sha256d(&b.header.to_bytes()), t) {
            b.header.nonce += 1;
        }
        b
    }

    /// Extiende `from` con `n` bloques; devuelve la punta. Hora de bloque = `T0 + altura`.
    fn extend(c: &mut Chain, from: Hash48, n: u64, pay: u8, now: u64) -> Hash48 {
        let mut cur = from;
        for _ in 0..n {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(c, &cur, T0 + h * 120, pay, 0);
            cur = c.accept_block(&b, now).unwrap();
            c.activate_best_chain(now).unwrap();
        }
        cur
    }

    fn coin_of(c: &Chain, id: &Hash48) -> bool {
        let b = c.block(id).unwrap().unwrap();
        let op = OutPoint {
            txid: ids::txid(&b.txs[0]),
            vout: 0,
        };
        quantic_consensus::UtxoView::coin(c.state(), &op).is_some()
    }

    #[test]
    fn genesis_cadena_lineal_y_reapertura() {
        let (mut c, store) = open();
        let g = c.tip().unwrap().id;
        assert_eq!(c.height(), 0);
        let now = T0 + 100_000;
        let tip = extend(&mut c, g, 30, 1, now);
        assert_eq!(c.height(), 30);
        assert_eq!(c.hash_at(30), Some(tip));
        assert!(coin_of(&c, &tip));
        let loc = c.locator();
        assert_eq!(loc.first(), Some(&tip));
        assert_eq!(loc.last(), Some(&g));
        // Reabrir: misma punta e índice.
        let c2 = Chain::open(store, ChainParams::regtest()).unwrap();
        assert_eq!(c2.tip().unwrap().id, tip);
        assert_eq!(c2.index().len(), 31);
        assert_eq!(c2.tip().unwrap().chainwork, c.tip().unwrap().chainwork);
    }

    #[test]
    /// La marca de red vale también sin génesis: una base abierta una vez como testnet (que
    /// todavía no tiene cadena) no se puede abrir como regtest ni como mainnet, y al revés.
    fn marca_de_red_sin_genesis() {
        let store: Arc<dyn KvStore> = Arc::new(MemoryStore::default());
        let t = Chain::open(store.clone(), ChainParams::testnet()).unwrap();
        assert!(t.tip().is_none());
        drop(t);
        assert!(matches!(
            Chain::open(store.clone(), ChainParams::regtest()),
            Err(ChainError::WrongNetwork(m)) if m == *b"QTI\x02"
        ));
        assert!(matches!(
            Chain::open(store.clone(), ChainParams::mainnet()),
            Err(ChainError::WrongNetwork(_))
        ));
        // La regtest rechazada no escribió nada: sigue siendo de testnet.
        assert!(Chain::open(store.clone(), ChainParams::testnet()).is_ok());
        assert!(matches!(
            Chain::open(store.clone(), ChainParams::regtest()),
            Err(ChainError::WrongNetwork(_))
        ));
        // Una base de antes de la marca (con datos y sin marca) se marca al abrirla bien.
        let (_c, legacy) = open();
        legacy
            .write(vec![Op::Delete(Column::Meta, META_NETWORK.to_vec())])
            .unwrap();
        assert!(Chain::open(legacy.clone(), ChainParams::regtest()).is_ok());
        assert_eq!(
            legacy.get(Column::Meta, META_NETWORK).unwrap().as_deref(),
            Some(&b"QTI\x03"[..])
        );
    }

    #[test]
    fn otra_red_o_sin_genesis() {
        let (_c, store) = open();
        assert!(matches!(
            Chain::open(store, ChainParams::testnet()),
            Err(ChainError::WrongNetwork(m)) if m == *b"QTI\x03"
        ));
        let mut m = Chain::open(Arc::new(MemoryStore::default()), ChainParams::mainnet()).unwrap();
        assert!(m.tip().is_none());
        let (c, _) = open();
        let b = child(&c, &c.tip().unwrap().id, T0 + 120, 1, 0);
        assert!(matches!(
            m.accept_block(&b, T0 + 1_000),
            Err(ChainError::NoGenesis)
        ));
    }

    #[test]
    fn poda_borra_lo_viejo_conserva_2_dias_y_sobrevive_al_reinicio() {
        let (mut c, store) = open();
        let now = T0 + 400_000;
        let g = c.tip().unwrap().id;
        let n = MIN_BLOCKS_TO_KEEP + 30;
        let tip = extend(&mut c, g, n, 1, now);
        assert_eq!(
            c.prune_height().unwrap(),
            0,
            "nodo archivo hasta que se poda"
        );
        assert_eq!(c.max_prunable_height(), 30);
        let before = c.stored_block_bytes();
        // Pedir de más no pasa del límite de 2 días.
        assert_eq!(c.prune_up_to(u64::MAX).unwrap(), 30);
        assert_eq!(c.prune_height().unwrap(), 30);
        assert!(c.stored_block_bytes() < before);
        let at = |c: &Chain, h| c.index().ancestor(&tip, h).unwrap().id;
        for h in 1..=30 {
            assert!(c.block(&at(&c, h)).unwrap().is_none(), "altura {h} podada");
        }
        for h in [0, 31, n - MIN_BLOCKS_TO_KEEP + 1, n] {
            assert!(
                c.block(&at(&c, h)).unwrap().is_some(),
                "altura {h} se conserva"
            );
        }
        // Idempotente.
        assert_eq!(c.prune_up_to(u64::MAX).unwrap(), 0);
        // Tras reabrir: misma punta, misma altura podada, los podados siguen sin datos.
        drop(c);
        let mut c = Chain::open(store, ChainParams::regtest()).unwrap();
        assert_eq!(c.tip().unwrap().id, tip);
        assert_eq!(c.prune_height().unwrap(), 30);
        let e = c.entry(&at(&c, 10)).unwrap();
        assert!(e.has(status::PRUNED) && e.has(status::HAVE_DATA));
        // La cadena sigue creciendo y una reorganización corta funciona: sus bloques y datos
        // para deshacer están dentro de lo conservado.
        let fork = at(&c, n - 2);
        let a = extend(&mut c, tip, 1, 1, now);
        let mut cur = fork;
        for _ in 0..5 {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(&c, &cur, T0 + h * 120 + 1, 2, 0);
            cur = c.accept_block(&b, now + 10).unwrap();
        }
        let r = c.activate_best_chain(now + 10).unwrap();
        assert_eq!((r.disconnected, r.connected), (3, 5));
        assert_eq!(c.tip().unwrap().id, cur);
        assert!(!coin_of(&c, &a));
    }

    #[test]
    fn poda_por_tamano_borra_solo_lo_necesario() {
        let (mut c, _) = open();
        let now = T0 + 400_000;
        let g = c.tip().unwrap().id;
        let tip = extend(&mut c, g, MIN_BLOCKS_TO_KEEP + 40, 1, now);
        let total = c.stored_block_bytes();
        let size = c.entry(&tip).unwrap().size;
        // Sobran ~10 bloques: se borran esos, los más viejos.
        let target = total - 10 * size;
        let n = c.prune_to_size(target).unwrap();
        assert!((10..=11).contains(&n), "borró {n}");
        assert!(c.stored_block_bytes() <= target);
        assert_eq!(c.prune_height().unwrap(), n as u64);
        // Un objetivo imposible se queda en el límite de 2 días.
        c.prune_to_size(0).unwrap();
        assert_eq!(c.prune_height().unwrap(), 40);
        // Sin exceso no borra nada.
        assert_eq!(c.prune_to_size(u64::MAX).unwrap(), 0);
    }

    /// #107: sin el registro de deshacer, ni la reorganización ni los índices ni el reescaneo de la
    /// cartera siguen como si el bloque no hubiera gastado nada: dan error y no cambian nada.
    #[test]
    fn sin_registro_de_deshacer_es_un_error() {
        let falta = |r: Result<(), ChainError>| {
            assert!(
                matches!(
                    r,
                    Err(ChainError::State(ChainStateError::Corrupt(
                        DecodeError::Invalid("falta el registro de deshacer")
                    )))
                ),
                "{r:?}"
            );
        };
        let (mut c, store) = open();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 2, 1, now);
        let punta = extend(&mut c, fork, 1, 1, now);
        let registro = store.get(Column::Undo, &punta.0).unwrap();
        assert_eq!(registro, Some(Vec::new()), "se escribe aunque esté vacío");
        store
            .write(vec![Op::Delete(Column::Undo, punta.0.to_vec())])
            .unwrap();

        falta(c.set_indices(Indices {
            tx: true,
            addr: true,
        }));
        falta(c.watch_import(vec![(to(1), Vec::new())], Some(1)).map(drop));

        // Una rama con más trabajo obliga a deshacer la punta.
        let mut cur = fork;
        for _ in 0..2 {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(&c, &cur, T0 + h * 120 + 1, 2, 0);
            cur = c.accept_block(&b, now + 10).unwrap();
        }
        falta(c.activate_best_chain(now + 10).map(drop));
        assert_eq!(c.tip().unwrap().id, punta);
        assert_eq!(c.state().tip().unwrap(), Some((punta, 3)));
        assert!(coin_of(&c, &punta), "el UTXO sigue como estaba");

        // Con el registro en su sitio, la misma reorganización funciona.
        store
            .write(vec![Op::Put(Column::Undo, punta.0.to_vec(), Vec::new())])
            .unwrap();
        c.activate_best_chain(now + 10).unwrap();
        assert_eq!(c.tip().unwrap().id, cur);
        assert!(!coin_of(&c, &punta));
    }

    #[test]
    fn reorg_corta_restaura_el_utxo() {
        let (mut c, _) = open();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 2, 1, now);
        let a = extend(&mut c, fork, 3, 1, now);
        assert_eq!(c.height(), 5);
        // Rama B, vista a tiempo, con más trabajo.
        let mut cur = fork;
        for _ in 0..4 {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(&c, &cur, T0 + h * 120 + 1, 2, 0);
            cur = c.accept_block(&b, now + 10).unwrap();
        }
        let r = c.activate_best_chain(now + 10).unwrap();
        assert_eq!((r.disconnected, r.connected), (3, 4));
        assert_eq!(c.tip().unwrap().id, cur);
        assert!(
            !coin_of(&c, &a),
            "la coinbase de la rama vieja salió del UTXO"
        );
        assert!(coin_of(&c, &cur));
        assert!(c.safe_mode().is_none());
        let tips = c.chain_tips();
        assert_eq!(tips[0].status, TipStatus::Active);
        assert!(
            tips.iter()
                .any(|t| t.id == a && t.status == TipStatus::ValidFork && t.branch_len == 3)
        );
    }

    #[test]
    fn rama_oculta_necesita_el_doble_de_trabajo() {
        let (mut c, _) = open();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 2, 1, now);
        let a = extend(&mut c, fork, 3, 1, now);
        // B aparece 10 min después que A: minada en secreto.
        let late = now + 600;
        let mut cur = fork;
        for i in 0..7u64 {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(&c, &cur, T0 + h * 120 + 1, 2, 0);
            cur = c.accept_block(&b, late).unwrap();
            c.activate_best_chain(late).unwrap();
            // 4..6 bloques (más que 3, menos que 2·3): se queda en A.
            if i < 6 {
                assert_eq!(c.tip().unwrap().id, a, "con {} bloques no alcanza", i + 1);
            }
        }
        assert_eq!(c.tip().unwrap().id, cur, "con 7 > 2·3 sí reorganiza");
    }

    #[test]
    fn reorg_profunda_entra_en_modo_seguro() {
        let (mut c, store) = open();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let a = extend(&mut c, g, 25, 1, now);
        let mut cur = g;
        for _ in 0..26 {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(&c, &cur, T0 + h * 120 + 1, 2, 0);
            cur = c.accept_block(&b, now).unwrap();
        }
        c.activate_best_chain(now).unwrap();
        assert_eq!(c.tip().unwrap().id, a, "no deshace 25 > 20 bloques");
        let sm = c.safe_mode().unwrap().clone();
        assert_eq!((sm.fork_height, sm.depth, sm.candidate), (0, 25, cur));
        // Persiste.
        let c2 = Chain::open(store, ChainParams::regtest()).unwrap();
        assert_eq!(c2.safe_mode(), Some(&sm));
    }

    #[test]
    fn bloque_invalido_marca_a_sus_hijos() {
        let (mut c, _) = open();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 2, 1, now);
        let a = extend(&mut c, fork, 1, 1, now);
        // B1 cobra de más (lo detecta connect_block, no check_block).
        let b1 = child(&c, &fork, T0 + 3 * 120 + 1, 2, 1);
        let b1id = c.accept_block(&b1, now).unwrap();
        let b2 = child(&c, &b1id, T0 + 4 * 120 + 1, 2, 0);
        let b2id = c.accept_block(&b2, now).unwrap();
        let r = c.activate_best_chain(now).unwrap();
        assert_eq!(r.failed, vec![b1id]);
        assert_eq!(c.tip().unwrap().id, a, "vuelve a la rama válida");
        assert!(c.entry(&b1id).unwrap().has(status::FAILED));
        assert!(c.entry(&b2id).unwrap().has(status::FAILED_CHILD));
        let b3 = child(&c, &b2id, T0 + 5 * 120 + 1, 2, 0);
        assert!(matches!(
            c.accept_block(&b3, now),
            Err(ChainError::FailedAncestor)
        ));
        assert!(matches!(
            c.accept_block(&b1, now),
            Err(ChainError::KnownInvalid)
        ));
    }

    #[test]
    fn huerfano_y_cuerpo_alterado() {
        let (mut c, _) = open();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let mut b = child(&c, &g, T0 + 120, 1, 0);
        let mut orphan = b.clone();
        orphan.header.prev_block = to(9);
        assert!(matches!(
            c.accept_block(&orphan, now),
            Err(ChainError::Orphan)
        ));
        // Cuerpo que no coincide con la raíz Merkle: se rechaza sin marcar el encabezado.
        let good = b.clone();
        b.txs[0].outputs[0].value = Amount(1);
        assert!(c.accept_block(&b, now).is_err());
        let id = ids::block_id(&b.header);
        assert!(!c.entry(&id).unwrap().failed());
        c.process_block(&good, now).unwrap();
        assert_eq!(c.tip().unwrap().id, id);
    }

    #[test]
    fn encabezado_del_futuro_o_con_bits_malos() {
        let (mut c, _) = open();
        let g = c.tip().unwrap().id;
        let b = child(&c, &g, T0 + 10_000, 1, 0);
        assert!(matches!(
            c.accept_block(&b, T0 + 10_000 - 601),
            Err(ChainError::Invalid(BlockError::TimeTooNew))
        ));
        // No queda marcado: con el reloj al día, entra.
        assert!(c.entry(&ids::block_id(&b.header)).is_none());
        c.process_block(&b, T0 + 10_000 - 600).unwrap();
        assert_eq!(c.height(), 1);
        let mut bad = child(&c, &g, T0 + 120, 1, 0);
        bad.header.bits = 0x1d00_ffff;
        assert!(matches!(
            c.accept_header(&bad.header, None, T0 + 1_000),
            Err(ChainError::Invalid(BlockError::BadBits))
        ));
    }

    /// Hora ≤ MTP: inválido siempre (y se marca).
    #[test]
    fn hora_no_posterior_a_la_mtp_es_invalida() {
        let (mut c, _) = open();
        let g = c.tip().unwrap().id;
        let mut b = child(&c, &g, T0 + 120, 1, 0);
        b.header.time = T0;
        assert!(matches!(
            c.accept_header(&b.header, None, T0 + 1_000),
            Err(ChainError::Invalid(BlockError::BadTime))
        ));
    }

    /// La hora futura se mira solo al aceptar el encabezado. Si después el reloj retrocede,
    /// conectar el bloque no la vuelve a mirar: nunca lo marca como inválido.
    #[test]
    fn reloj_que_retrocede_no_marca_el_bloque() {
        let (mut c, _) = open();
        let g = c.tip().unwrap().id;
        let b = child(&c, &g, T0 + 10_000, 1, 0);
        let id = c.accept_block(&b, T0 + 10_000).unwrap();
        let r = c.activate_best_chain(T0 + 10_000 - 601).unwrap();
        assert!(r.failed.is_empty());
        assert!(!c.entry(&id).unwrap().failed());
        assert_eq!(c.tip().unwrap().id, id);
    }

    #[test]
    fn checkpoint_rechaza_ramas_que_lo_contradicen() {
        let (mut c, _) = open();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 2, 1, now);
        let a = extend(&mut c, fork, 3, 1, now);
        let a3 = c.hash_at(3).unwrap();
        // Rama B ya conocida a la altura 3 (sin activar todavía).
        let b3 = child(&c, &fork, T0 + 3 * 120 + 1, 2, 0);
        let b3id = c.accept_block(&b3, now).unwrap();
        c.insert_checkpoint(3, a3, a3.0.to_vec(), now).unwrap();
        assert!(c.entry(&b3id).unwrap().failed());
        let b4 = child(&c, &b3id, T0 + 4 * 120 + 1, 2, 0);
        assert!(c.accept_block(&b4, now).is_err());
        let b3x = child(&c, &fork, T0 + 3 * 120 + 7, 3, 0);
        assert!(matches!(
            c.accept_block(&b3x, now),
            Err(ChainError::Checkpoint)
        ));
        assert_eq!(c.tip().unwrap().id, a);
        // Un checkpoint que contradice la cadena activa la hace retroceder.
        let (mut d, _) = open();
        let dg = d.tip().unwrap().id;
        let dfork = extend(&mut d, dg, 2, 1, now);
        extend(&mut d, dfork, 3, 1, now);
        let mut cur = dfork;
        for _ in 0..2 {
            let h = d.entry(&cur).unwrap().height + 1;
            cur = d
                .accept_block(&child(&d, &cur, T0 + h * 120 + 1, 2, 0), now)
                .unwrap();
        }
        let other3 = d.index().ancestor(&cur, 3).unwrap().id;
        d.insert_checkpoint(3, other3, other3.0.to_vec(), now)
            .unwrap();
        assert_eq!(d.tip().unwrap().id, cur, "pasa a la única rama compatible");
    }

    /// Un checkpoint obliga hasta la altura `h + checkpoint_validity`, sin incluirla (C15).
    #[test]
    fn un_checkpoint_caduca() {
        assert_eq!(ChainParams::mainnet().checkpoint_validity, 262_800);
        let (mut c, _) = open();
        c.params.checkpoint_validity = 10;
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 2, 1, now);
        let a = extend(&mut c, fork, 1, 1, now);
        c.insert_checkpoint(3, a, a.0.to_vec(), now).unwrap();
        // Otro bloque de altura 3.
        let otro = child(&c, &fork, T0 + 3 * 120 + 7, 2, 0);
        let a = extend(&mut c, a, 9, 1, now);
        assert_eq!((c.height(), c.checkpoint_at(3).is_some()), (12, true));
        assert!(matches!(
            c.accept_block(&otro, now),
            Err(ChainError::Checkpoint)
        ));
        extend(&mut c, a, 1, 1, now);
        assert_eq!((c.height(), c.checkpoint_at(3)), (13, None));
        let id = c.accept_block(&otro, now).unwrap();
        let hijo = child(&c, &id, T0 + 4 * 120 + 7, 2, 0);
        c.accept_block(&hijo, now).unwrap();
    }

    const AMBOS: Indices = Indices {
        tx: true,
        addr: true,
    };

    fn dump(s: &dyn KvStore, col: Column) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut v = Vec::new();
        s.for_each(col, &mut |k, x| {
            v.push((k.to_vec(), x.to_vec()));
            true
        })
        .unwrap();
        v
    }

    fn cb_txid(c: &Chain, id: &Hash48) -> Hash48 {
        ids::txid(&c.block(id).unwrap().unwrap().txs[0])
    }

    /// Reorganización de 3 bloques con los índices encendidos: lo de la rama vieja sale de los
    /// dos índices y entra lo de la nueva.
    #[test]
    fn reorg_de_3_deshace_los_indices() {
        let (mut c, _) = open();
        c.set_indices(AMBOS).unwrap();
        let now = T0 + 100_000;
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 2, 1, now);
        let a = extend(&mut c, fork, 3, 1, now);
        let viejas: Vec<Hash48> = (3..=5)
            .map(|h| cb_txid(&c, &c.hash_at(h).unwrap()))
            .collect();
        for t in &viejas {
            assert!(c.state().tx_location(t).unwrap().is_some());
        }
        assert_eq!(c.state().addr_events(&to(1)).unwrap().len(), 5);
        let mut cur = fork;
        for _ in 0..4 {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(&c, &cur, T0 + h * 120 + 1, 2, 0);
            cur = c.accept_block(&b, now + 10).unwrap();
        }
        let r = c.activate_best_chain(now + 10).unwrap();
        assert_eq!((r.disconnected, r.connected), (3, 4));
        assert_ne!(c.tip().unwrap().id, a);
        for t in &viejas {
            assert_eq!(c.state().tx_location(t).unwrap(), None, "sigue en txindex");
        }
        let ev = c.state().addr_events(&to(1)).unwrap();
        assert_eq!(ev.iter().map(|e| e.height).collect::<Vec<_>>(), vec![1, 2]);
        let nuevas = c.state().addr_events(&to(2)).unwrap();
        assert_eq!(
            nuevas.iter().map(|e| e.height).collect::<Vec<_>>(),
            vec![3, 4, 5, 6]
        );
        let loc = c.state().tx_location(&cb_txid(&c, &cur)).unwrap().unwrap();
        assert_eq!((loc.block, loc.height, loc.position), (cur, 6, 0));
    }

    /// Encender los índices en una cadena que ya existe los reconstruye igual que si hubieran
    /// estado siempre; apagarlos borra la marca y volver a encenderlos los rehace.
    #[test]
    fn reconstruir_da_lo_mismo() {
        let now = T0 + 100_000;
        let (mut siempre, s1) = open();
        siempre.set_indices(AMBOS).unwrap();
        let (mut despues, s2) = open();
        for c in [&mut siempre, &mut despues] {
            let g = c.tip().unwrap().id;
            extend(c, g, 12, 3, now);
        }
        assert!(dump(s2.as_ref(), Column::TxIndex).is_empty());
        despues.set_indices(AMBOS).unwrap();
        for col in [Column::TxIndex, Column::AddrIndex] {
            assert!(!dump(s1.as_ref(), col).is_empty());
            assert_eq!(dump(s1.as_ref(), col), dump(s2.as_ref(), col), "{col:?}");
        }
        // Apagado mientras llegan bloques: al volver a encenderlo, se rehace al día.
        despues.set_indices(Indices::default()).unwrap();
        for c in [&mut siempre, &mut despues] {
            let t = c.tip().unwrap().id;
            extend(c, t, 3, 4, now);
        }
        assert!(
            despues
                .state()
                .tx_location(&cb_txid(&despues, &despues.tip().unwrap().id))
                .unwrap()
                .is_none()
        );
        despues.set_indices(AMBOS).unwrap();
        for col in [Column::TxIndex, Column::AddrIndex] {
            assert_eq!(dump(s1.as_ref(), col), dump(s2.as_ref(), col), "{col:?}");
        }
        // Reabrir con la marca puesta no reconstruye (el índice ya está al día).
        let mut otra = Chain::open(s2.clone(), ChainParams::regtest()).unwrap();
        s2.write(vec![Op::Put(Column::TxIndex, vec![0xee], vec![1])])
            .unwrap();
        otra.set_indices(AMBOS).unwrap();
        assert_eq!(s2.get(Column::TxIndex, &[0xee]).unwrap(), Some(vec![1]));
    }

    /// Índices y poda no conviven: ni encender índices en una base podada ni podar con índices.
    #[test]
    fn indices_y_poda_no_conviven() {
        let now = T0 + 400_000;
        let (mut c, _) = open();
        let g = c.tip().unwrap().id;
        extend(&mut c, g, MIN_BLOCKS_TO_KEEP + 5, 1, now);
        c.set_indices(AMBOS).unwrap();
        let e = c.prune_up_to(3).unwrap_err().to_string();
        assert!(e.contains("no se poda"), "{e}");
        assert_eq!(c.prune_height().unwrap(), 0);
        c.set_indices(Indices::default()).unwrap();
        assert!(c.prune_up_to(3).unwrap() > 0);
        for i in [
            AMBOS,
            Indices {
                tx: true,
                addr: false,
            },
            Indices {
                tx: false,
                addr: true,
            },
        ] {
            let e = c.set_indices(i).unwrap_err().to_string();
            assert!(e.contains("podada"), "{e}");
        }
        assert_eq!(c.state().indices(), Indices::default());
    }

    /// Cartera vigilada: importar con reescaneo encuentra lo ya confirmado (lo mismo que
    /// `addrindex`), sin reescaneo solo lo que llega después; una reorganización la deshace; los
    /// datos sobreviven a reabrir; con poda, reescanear lo podado falla sin agregar nada.
    #[test]
    fn cartera_vigilada_importar_reorg_y_poda() {
        let now = T0 + 400_000;
        let (mut c, store) = open();
        c.set_indices(AMBOS).unwrap();
        let g = c.tip().unwrap().id;
        let fork = extend(&mut c, g, 3, 1, now);
        let a = extend(&mut c, fork, 3, 1, now);
        assert_eq!(
            c.watch_import(vec![(to(1), b"uno".to_vec())], Some(0))
                .unwrap(),
            1
        );
        assert_eq!(
            c.state().wallet_events(&to(1)).unwrap(),
            c.state().addr_events(&to(1)).unwrap()
        );
        assert_eq!(c.state().wallet_events(&to(1)).unwrap().len(), 6);
        // Sin addrindex se recorren los bloques: da lo mismo que copiar del índice.
        let (mut sin, s2) = open();
        let g2 = sin.tip().unwrap().id;
        let f2 = extend(&mut sin, g2, 3, 1, now);
        extend(&mut sin, f2, 3, 1, now);
        sin.watch_import(vec![(to(1), b"uno".to_vec())], Some(0))
            .unwrap();
        assert_eq!(
            dump(s2.as_ref(), Column::Wallet),
            dump(store.as_ref(), Column::Wallet)
        );
        // Sin reescaneo: nada de lo anterior; sí lo que llega después.
        c.watch_import(vec![(to(2), b"dos".to_vec())], None)
            .unwrap();
        assert!(c.state().wallet_events(&to(2)).unwrap().is_empty());
        // Ya vigilado: no cuenta como nuevo ni cambia sus datos.
        assert_eq!(
            c.watch_import(vec![(to(1), b"otro".to_vec())], Some(0))
                .unwrap(),
            0
        );
        let _ = c.state().take_wallet_txs();
        // Reorganización de 3: lo de la rama vieja sale de la cartera y entra lo de la nueva.
        let mut cur = fork;
        for _ in 0..4 {
            let h = c.entry(&cur).unwrap().height + 1;
            let b = child(&c, &cur, T0 + h * 120 + 1, 2, 0);
            cur = c.accept_block(&b, now + 10).unwrap();
        }
        c.activate_best_chain(now + 10).unwrap();
        assert_ne!(c.tip().unwrap().id, a);
        let ev = c.state().wallet_events(&to(1)).unwrap();
        assert_eq!(
            ev.iter().map(|e| e.height).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(ev, c.state().addr_events(&to(1)).unwrap());
        let ev2 = c.state().wallet_events(&to(2)).unwrap();
        assert_eq!(
            ev2.iter().map(|e| e.height).collect::<Vec<_>>(),
            vec![4, 5, 6, 7]
        );
        // Las 4 coinbase nuevas quedan para txnotify, con su bloque.
        let p = c.state().take_wallet_txs();
        assert_eq!(p.len(), 4);
        assert_eq!(p[3].block, cur);
        assert!(c.state().take_wallet_txs().is_empty());
        // Reabrir: se recuerdan las vigiladas y sus datos.
        drop(c);
        let mut c = Chain::open(store.clone(), ChainParams::regtest()).unwrap();
        assert_eq!(c.state().watched().len(), 2);
        let meta = c.state().wallet_meta().unwrap();
        assert!(meta.contains(&(to(1), b"uno".to_vec())));
        assert!(c.state().set_wallet_meta(&to(2), b"2".to_vec()).unwrap());
        assert!(!c.state().set_wallet_meta(&to(9), b"9".to_vec()).unwrap());
        // Poda: reescanear lo podado falla sin agregar nada; desde después, funciona.
        c.set_indices(Indices::default()).unwrap();
        let t = c.tip().unwrap().id;
        extend(&mut c, t, MIN_BLOCKS_TO_KEEP + 5, 3, now + 20);
        assert!(c.prune_up_to(3).unwrap() > 0);
        let e = c
            .watch_import(vec![(to(3), Vec::new())], Some(0))
            .unwrap_err()
            .to_string();
        assert!(e.contains("¿poda?"), "{e}");
        assert!(!c.state().watched().contains(&to(3)));
        c.watch_import(vec![(to(3), Vec::new())], Some(10)).unwrap();
        let ev3 = c.state().wallet_events(&to(3)).unwrap();
        assert_eq!(ev3.first().map(|e| e.height), Some(10));
    }

    #[test]
    fn mina_en_regtest_y_no_fuera() {
        let (mut c, _) = open();
        for i in 1..=5u64 {
            let b = c.mine_regtest_block(to(1), T0 + i * 120).unwrap();
            c.process_block(&b, T0 + i * 120).unwrap();
        }
        assert_eq!(c.height(), 5);
        let m = Chain::open(Arc::new(MemoryStore::default()), ChainParams::mainnet()).unwrap();
        assert!(matches!(
            m.mine_regtest_block(to(1), T0),
            Err(ChainError::RegtestOnly)
        ));
    }
}
