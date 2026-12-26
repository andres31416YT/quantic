//! Sincronización por encabezados y descarga paralela de bloques (M0-2).
//!
//! * **Encabezados primero.** Durante la descarga inicial (IBD) se sincronizan encabezados con un
//!   solo par a la vez; fuera de ella, con todos. Con poco trabajo acumulado pasan por la
//!   [presincronización](crate::presync).
//! * **Bloques en paralelo.** Solo dentro de una ventana de 1.024 bloques sobre la punta, hasta
//!   16 en vuelo por par y no más de 256 MB estimados en vuelo en total (cada bloque cuenta
//!   como el límite de tamaño vigente, el peor caso).
//! * **Plazos adaptativos.** Un bloque pedido vence a `intervalo · (1 + 0,5 · pares que
//!   descargan)`. Si la ventana está trabada por un par lento, se le corta a los 2 s; el plazo
//!   se duplica en cada corte (hasta 64 s) y baja de a poco cuando la punta avanza.
//! * **Difusión.** Con una punta nueva y fuera de IBD se anuncia con `headers` (a quien pidió
//!   `sendheaders`) o con `inv`, una sola vez por par. Un bloque propio (`generatetoaddress`,
//!   `submitauxblock`) se anuncia en cuanto el RPC publica la punta, ya validado y guardado: el
//!   bucle se despierta con ese aviso y no espera a su `tick`, que queda de respaldo.
//! * **Bloques compactos (M0-3).** Fuera de IBD, los bloques hasta 2 por encima de la punta se
//!   piden como `cmpctblock` y se arman con la mempool ([`crate::compact`]); lo que falta se pide
//!   con `getblocktxn`. Si no se pueden armar (choque de ids cortos), se pide el bloque completo
//!   al mismo par. Se sirven compactos los bloques a ≤ 10 de la punta, y `getblocktxn` solo
//!   para esos.
//! * **Checkpoints (M0-9).** Uno nuevo se verifica (primero lo barato: que alcancen los
//!   custodios; después las 2 firmas de cada uno), se guarda firmado y se reenvía a cada par
//!   que no lo tenga, también a los que se conectan después. Firmas inválidas castigan; uno ya
//!   conocido o caducado se ignora.
//! * **Datos hostiles.** Encabezados o bloques inválidos castigan al par. Un bloque que no se
//!   pidió solo se acepta si trae más trabajo que la punta.
//!
//! El estado es puro (sin E/S). [`run`] lo conecta con el gestor de conexiones.
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_chainstate::{
    Chain, ChainError,
    chain::{MIN_BLOCKS_TO_KEEP, header_work},
    index::status,
};
use quantic_consensus::{
    BlockError,
    checkpoint::{self, Checkpoint},
};
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_p2p::{
    MAX_HEADERS, MAX_LOCATOR, MAX_MESSAGE_BYTES,
    banman::Misbehavior,
    compact::{BlockTxn, CompactBlock, GetBlockTxn},
    connman::ConnMan,
    message::{HeaderEntry, InvKind, Message},
    peer::{NODE_NETWORK, PeerEvent, PeerInfo, unix_now},
};
use quantic_primitives::{Block, Hash48};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::{
    compact::{self, Partial, Reconstruct},
    pool,
    presync::{Presync, Step},
    relay::{Action as RelayAction, RelayConfig, TxRelay},
};

/// Configuración.
#[derive(Clone, Copy, Debug)]
pub struct SyncConfig {
    /// Bloques por encima de la punta que se pueden pedir.
    pub window: u64,
    /// Bloques en vuelo por par.
    pub per_peer: usize,
    /// Bytes estimados en vuelo en total.
    pub max_inflight_bytes: u64,
    /// Plazo inicial de atasco de la ventana.
    pub stall_min: Duration,
    /// Plazo máximo de atasco.
    pub stall_max: Duration,
    /// Plazo de respuesta a `getheaders`.
    pub headers_timeout: Duration,
    /// En la sincronización inicial, plazo del par de encabezados antes de pasarle el turno a
    /// otro (sin castigarlo: estar atrasado o lento no es mala conducta).
    pub headers_switch: Duration,
    /// Cada cuánto corre `tick`.
    pub tick: Duration,
    /// Poda: bytes de bloques que se conservan (0 = nodo archivo, no se borra nada).
    pub prune_bytes: u64,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            window: 1_024,
            per_peer: 16,
            max_inflight_bytes: 256 * 1024 * 1024,
            stall_min: Duration::from_secs(2),
            stall_max: Duration::from_secs(64),
            headers_timeout: Duration::from_secs(120),
            headers_switch: Duration::from_secs(20),
            tick: Duration::from_millis(250),
            prune_bytes: 0,
        }
    }
}

/// Lo que hay que hacer afuera.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Enviar un mensaje.
    Send(SocketAddr, Message),
    /// Cortar la conexión (lento, atascado, sin respuesta).
    Disconnect(SocketAddr, String),
    /// Castigar: mandó datos de consenso inválidos.
    Punish(SocketAddr, String),
}

/// Bloques que se sirven por `getdata` (el resto va en `notfound`).
const MAX_BLOCKS_PER_GETDATA: usize = 16;
/// Encabezados que no encadenan antes de cortar al par.
const MAX_UNCONNECTING: u32 = 10;
/// Tras un encabezado con hora futura para nuestro reloj (`TimeTooNew`, `Step::Future`), se le
/// vuelven a pedir los encabezados al par pasado este tiempo, sin castigo.
const FUTURE_RETRY: Duration = Duration::from_secs(30);
/// Encabezados por anuncio; con más se anuncia por `inv`.
const MAX_ANNOUNCE_HEADERS: usize = 8;
/// Bloques por encima de la punta que se piden compactos (fuera de IBD).
const COMPACT_AHEAD: u64 = 2;
/// Profundidad máxima de un bloque que se sirve compacto o con `getblocktxn`.
const COMPACT_SERVE_DEPTH: u64 = 10;
/// Tras un `notfound` de un bloque, no se le vuelve a pedir ese bloque al mismo par antes de
/// este plazo; se dobla con cada `notfound` suyo del mismo bloque, hasta
/// [`NOTFOUND_RETRY_MAX`]. Mientras tanto, otro par que lo tenga lo recibe enseguida. No es
/// un castigo: un par honesto puede no tener todavía el bloque o haberlo borrado.
const NOTFOUND_RETRY_MIN: Duration = Duration::from_secs(2);
/// Tope del plazo de [`NOTFOUND_RETRY_MIN`].
const NOTFOUND_RETRY_MAX: Duration = Duration::from_secs(60);
/// Un `notfound` cuyo plazo venció hace más que esto sin que se le volviera a pedir el bloque a
/// ese par (ya no hacía falta) se olvida. Uno con el plazo vigente no se olvida nunca: el
/// registro de cada par tiene sitio para toda la ventana ([`SyncConfig::window`]), y con el
/// registro lleno no se le piden bloques nuevos a ese par.
const NOTFOUND_FORGET: Duration = Duration::from_secs(600);

/// Contadores de bloques compactos recibidos.
#[derive(Debug, Default)]
pub struct CompactStats {
    /// Armados solo con la mempool.
    pub from_mempool: AtomicU64,
    /// Armados tras un `getblocktxn`.
    pub with_getblocktxn: AtomicU64,
    /// No se pudieron armar: se pidió el bloque completo.
    pub fallback: AtomicU64,
}

#[derive(Debug, Default)]
struct Peer {
    send_headers: bool,
    /// El bloque de más trabajo que sabemos que tiene (nos lo anunció o nos lo mandó).
    best_known: Option<Hash48>,
    /// El último bloque que le anunciamos o le servimos por `headers`: sabe que lo tenemos.
    best_sent: Option<Hash48>,
    /// Ya nos dio todos los encabezados que tenía: en la sincronización inicial no se le
    /// vuelve a preguntar hasta que anuncie algo nuevo.
    headers_done: bool,
    /// Anunció algo mientras le esperábamos encabezados: se le vuelve a pedir al terminar.
    reask: bool,
    in_flight: usize,
    unconnecting: u32,
    presync: Option<Presync>,
    headers_asked: Option<Instant>,
    /// Mandó un encabezado con hora futura para nuestro reloj: se le vuelven a pedir los
    /// encabezados a esta hora.
    retry_headers: Option<Instant>,
    /// Altura del checkpoint más alto que sabemos que tiene.
    checkpoint: Option<u64>,
    /// Nodo podado (`NODE_NETWORK_LIMITED` sin `NODE_NETWORK`): solo tiene los últimos
    /// [`MIN_BLOCKS_TO_KEEP`] bloques.
    limited: bool,
    /// Bloques que nos respondió con `notfound`: desde cuándo se le pueden volver a pedir y
    /// cuántas veces lo respondió ([`NOTFOUND_RETRY_MIN`]).
    notfound: HashMap<Hash48, (Instant, u32)>,
}

#[derive(Debug, Clone, Copy)]
struct Flight {
    peer: SocketAddr,
    since: Instant,
}

/// Estado de la sincronización.
#[derive(Debug)]
pub struct Sync {
    cfg: SyncConfig,
    peers: HashMap<SocketAddr, Peer>,
    flights: HashMap<Hash48, Flight>,
    headers_peer: Option<SocketAddr>,
    stall: Duration,
    ibd: bool,
    partials: HashMap<Hash48, (SocketAddr, Box<Partial>)>,
    stats: Arc<CompactStats>,
}

fn entry(
    h: &quantic_primitives::BlockHeader,
    aux: Option<quantic_primitives::AuxPow>,
) -> HeaderEntry {
    HeaderEntry {
        header: h.clone(),
        aux_pow: aux,
    }
}

impl Sync {
    /// Nuevo.
    pub fn new(cfg: SyncConfig) -> Self {
        Self {
            stall: cfg.stall_min,
            cfg,
            peers: HashMap::new(),
            flights: HashMap::new(),
            headers_peer: None,
            ibd: true,
            partials: HashMap::new(),
            stats: Arc::default(),
        }
    }

    /// Con contadores compartidos.
    pub fn with_stats(cfg: SyncConfig, stats: Arc<CompactStats>) -> Self {
        Self {
            stats,
            ..Self::new(cfg)
        }
    }

    /// Bloques en vuelo.
    pub fn in_flight(&self) -> usize {
        self.flights.len()
    }

    /// Plazo de atasco vigente.
    pub fn stall_timeout(&self) -> Duration {
        self.stall
    }

    fn locator_from_best(chain: &Chain) -> Vec<Hash48> {
        chain
            .best_header()
            .map(|b| chain.index().locator(&b.id, MAX_LOCATOR))
            .unwrap_or_default()
    }

    fn ask_headers(&mut self, chain: &Chain, addr: SocketAddr, now: Instant) -> Vec<Action> {
        if chain.tip().is_none() {
            return Vec::new();
        }
        if let Some(p) = self.peers.get_mut(&addr) {
            // Un solo `getheaders` en curso por par. Una respuesta duplicada no encadenaría con
            // la presincronización y el par terminaría castigado sin culpa.
            if p.presync.is_some() || p.headers_asked.is_some() {
                p.reask = true;
                return Vec::new();
            }
            p.headers_asked = Some(now);
        }
        vec![Action::Send(
            addr,
            Message::GetHeaders(Self::locator_from_best(chain)),
        )]
    }

    /// Par listo.
    pub fn on_ready(
        &mut self,
        chain: &Chain,
        addr: SocketAddr,
        info: &PeerInfo,
        now_unix: u64,
        now: Instant,
    ) -> Vec<Action> {
        self.peers.insert(
            addr,
            Peer {
                limited: info.services & NODE_NETWORK == 0,
                ..Peer::default()
            },
        );
        let mut out = vec![Action::Send(addr, Message::SendHeaders)];
        let ibd = chain.is_ibd(now_unix);
        self.ibd = ibd;
        if !ibd || self.headers_peer.is_none() {
            if ibd {
                self.headers_peer = Some(addr);
            }
            out.extend(self.ask_headers(chain, addr, now));
        }
        out
    }

    /// En la sincronización inicial se piden encabezados a un solo par a la vez. Si no hay
    /// ninguno, se elige el primero (por dirección, para que sea determinista) que no nos haya
    /// dado ya todo lo que tenía.
    fn next_headers_peer(&mut self, chain: &Chain, now: Instant) -> Vec<Action> {
        if !self.ibd || self.headers_peer.is_some() {
            return Vec::new();
        }
        let next = self
            .peers
            .iter()
            .filter(|(_, p)| !p.headers_done && p.presync.is_none())
            .map(|(a, _)| *a)
            .min();
        let Some(addr) = next else {
            return Vec::new();
        };
        debug!(%addr, "nuevo par de encabezados");
        self.headers_peer = Some(addr);
        self.ask_headers(chain, addr, now)
    }

    /// Par desconectado: sus bloques en vuelo vuelven a la cola.
    pub fn on_disconnect(&mut self, addr: SocketAddr) {
        self.peers.remove(&addr);
        self.flights.retain(|_, f| f.peer != addr);
        self.partials.retain(|_, (a, _)| *a != addr);
        if self.headers_peer == Some(addr) {
            self.headers_peer = None;
        }
    }

    /// Mensaje de un par listo.
    pub fn on_message(
        &mut self,
        chain: &mut Chain,
        addr: SocketAddr,
        msg: Message,
        now_unix: u64,
        now: Instant,
    ) -> Vec<Action> {
        if !self.peers.contains_key(&addr) {
            return Vec::new();
        }
        self.ibd = chain.is_ibd(now_unix);
        let mut out = match msg {
            Message::SendHeaders => {
                if let Some(p) = self.peers.get_mut(&addr) {
                    p.send_headers = true;
                }
                Vec::new()
            }
            Message::GetHeaders(loc) => self.serve_headers(chain, addr, &loc),
            Message::GetData(items) => self.serve_blocks(chain, addr, &items),
            Message::Headers(v) => self.on_headers(chain, addr, v, now_unix, now),
            Message::Block(b) => self.on_block(chain, addr, &b, now_unix),
            Message::GetBlockTxn(g) => self.serve_blocktxn(chain, addr, &g),
            Message::Checkpoint(cp) => self.on_checkpoint(chain, addr, &cp, now_unix),
            Message::BlockTxn(bt) => self.on_blocktxn(chain, addr, bt, now_unix),
            Message::Inv(items) => {
                let unknown = items
                    .iter()
                    .any(|(k, id)| *k == InvKind::Block && chain.entry(id).is_none());
                if unknown {
                    // Anunció algo nuevo: vuelve a ser candidato a par de encabezados.
                    if let Some(p) = self.peers.get_mut(&addr) {
                        p.headers_done = false;
                    }
                    self.ask_headers(chain, addr, now)
                } else {
                    Vec::new()
                }
            }
            Message::NotFound(items) => {
                for (k, id) in items {
                    if k != InvKind::Tx && self.flights.get(&id).is_some_and(|f| f.peer == addr) {
                        self.flights.remove(&id);
                        if let Some(p) = self.peers.get_mut(&addr) {
                            p.in_flight = p.in_flight.saturating_sub(1);
                            Self::note_notfound(p, id, now);
                        }
                    }
                    // Su compacto a medias tampoco sirve ya: si quedara, el compacto del mismo
                    // bloque que mande otro par se ignoraría.
                    if k != InvKind::Tx && self.partials.get(&id).is_some_and(|(a, _)| *a == addr) {
                        self.partials.remove(&id);
                    }
                }
                Vec::new()
            }
            _ => Vec::new(),
        };
        out.extend(self.request_blocks(chain, now));
        out
    }

    fn serve_headers(&mut self, chain: &Chain, addr: SocketAddr, loc: &[Hash48]) -> Vec<Action> {
        // Un margen bajo el tope de trama para el encabezado del mensaje.
        let max_bytes = MAX_MESSAGE_BYTES - 64 * 1024;
        match chain.headers_after(loc, MAX_HEADERS, max_bytes) {
            Ok(v) => {
                // Ya sabe que tenemos hasta el último que le mandamos.
                if let (Some((h, _)), Some(p)) = (v.last(), self.peers.get_mut(&addr)) {
                    p.best_sent = Some(ids::block_id(h));
                }
                vec![Action::Send(
                    addr,
                    Message::Headers(v.into_iter().map(|(h, a)| entry(&h, a)).collect()),
                )]
            }
            Err(e) => {
                warn!("no se pudieron leer encabezados: {e}");
                Vec::new()
            }
        }
    }

    fn serve_blocks(
        &self,
        chain: &Chain,
        addr: SocketAddr,
        items: &[(InvKind, Hash48)],
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let mut missing = Vec::new();
        let mut served = 0;
        let tip_h = chain.tip().map_or(0, |t| t.height);
        for (k, id) in items {
            if *k == InvKind::Tx || served >= MAX_BLOCKS_PER_GETDATA {
                missing.push((*k, *id));
                continue;
            }
            match chain.block(id) {
                Ok(Some(b)) => {
                    served += 1;
                    let recent = chain
                        .entry(id)
                        .is_some_and(|e| tip_h.saturating_sub(e.height) <= COMPACT_SERVE_DEPTH);
                    let m = if *k == InvKind::CmpctBlock && recent {
                        let nonce = u64::from_le_bytes(
                            quantic_crypto::rng::array::<8>().unwrap_or([0x5a; 8]),
                        );
                        Message::CmpctBlock(Box::new(compact::build(&b, nonce)))
                    } else {
                        Message::Block(Box::new(b))
                    };
                    out.push(Action::Send(addr, m));
                }
                _ => missing.push((*k, *id)),
            }
        }
        if !missing.is_empty() {
            out.push(Action::Send(addr, Message::NotFound(missing)));
        }
        out
    }

    /// `getblocktxn`: las transacciones pedidas de un bloque a ≤ 10 de la punta; índices fuera
    /// del bloque cortan. De uno más hondo, el bloque completo: se pudo servir compacto justo
    /// antes de que la punta avanzara, y sin respuesta el que lo pidió se quedaba esperando todo
    /// el plazo del vuelo (como Bitcoin Core con `MAX_BLOCKTXN_DEPTH`). Si no se tiene el bloque
    /// o no se puede leer, `notfound`: así el otro lo pide a otro par en vez de esperar.
    fn serve_blocktxn(&self, chain: &Chain, addr: SocketAddr, g: &GetBlockTxn) -> Vec<Action> {
        let tip_h = chain.tip().map_or(0, |t| t.height);
        let no_esta = || {
            vec![Action::Send(
                addr,
                Message::NotFound(vec![(InvKind::Block, g.block)]),
            )]
        };
        let Some(e) = chain.entry(&g.block) else {
            return no_esta();
        };
        let recent = tip_h.saturating_sub(e.height) <= COMPACT_SERVE_DEPTH;
        let Ok(Some(b)) = chain.block(&g.block) else {
            return no_esta();
        };
        if g.indexes.iter().any(|i| *i as usize >= b.txs.len()) {
            return vec![Action::Disconnect(
                addr,
                "getblocktxn fuera del bloque".into(),
            )];
        }
        if !recent {
            return vec![Action::Send(addr, Message::Block(Box::new(b)))];
        }
        let mut txs = Vec::with_capacity(g.indexes.len());
        for i in &g.indexes {
            match b.txs.get(*i as usize) {
                Some(t) => txs.push(t.clone()),
                None => {
                    return vec![Action::Disconnect(
                        addr,
                        "getblocktxn fuera del bloque".into(),
                    )];
                }
            }
        }
        vec![Action::Send(
            addr,
            Message::BlockTxn(BlockTxn {
                block: g.block,
                txs,
            }),
        )]
    }

    /// Bloque compacto pedido a este par: se arma con la mempool.
    pub fn on_cmpct(
        &mut self,
        chain: &mut Chain,
        mp: &Mempool,
        addr: SocketAddr,
        cb: CompactBlock,
        now_unix: u64,
    ) -> Vec<Action> {
        if !self.peers.contains_key(&addr) {
            return Vec::new();
        }
        self.ibd = chain.is_ibd(now_unix);
        let id = ids::block_id(&cb.header);
        // Solo lo que se le pidió a este par (sin pedir, nada: ni se arma ni se castiga). Los
        // pedidos siguientes salen en el próximo `tick`.
        if self.flights.get(&id).is_some_and(|f| f.peer == addr) && !self.partials.contains_key(&id)
        {
            let r = Partial::start(cb, mp, &[]);
            self.on_reconstruct(chain, addr, r, false, now_unix)
        } else {
            Vec::new()
        }
    }

    fn on_blocktxn(
        &mut self,
        chain: &mut Chain,
        addr: SocketAddr,
        bt: BlockTxn,
        now_unix: u64,
    ) -> Vec<Action> {
        if !self
            .partials
            .get(&bt.block)
            .is_some_and(|(a, _)| *a == addr)
        {
            return Vec::new();
        }
        let Some((_, p)) = self.partials.remove(&bt.block) else {
            return Vec::new();
        };
        match p.fill(bt.txs) {
            Some(r) => self.on_reconstruct(chain, addr, r, true, now_unix),
            None => vec![Action::Disconnect(addr, "blocktxn mal formado".into())],
        }
    }

    fn on_reconstruct(
        &mut self,
        chain: &mut Chain,
        addr: SocketAddr,
        r: Reconstruct,
        asked: bool,
        now_unix: u64,
    ) -> Vec<Action> {
        match r {
            Reconstruct::Done(b) => {
                let c = if asked {
                    &self.stats.with_getblocktxn
                } else {
                    &self.stats.from_mempool
                };
                c.fetch_add(1, Ordering::Relaxed);
                self.on_block(chain, addr, &b, now_unix)
            }
            Reconstruct::Missing(p, indexes) if !asked => {
                let id = p.block_id();
                self.partials.insert(id, (addr, p));
                vec![Action::Send(
                    addr,
                    Message::GetBlockTxn(GetBlockTxn { block: id, indexes }),
                )]
            }
            Reconstruct::Missing(p, _) => self.fallback(addr, p.block_id()),
            Reconstruct::Collision(id) => self.fallback(addr, id),
        }
    }

    /// Choque de ids cortos (o raíces que no coinciden): el bloque completo, al mismo par y con
    /// el mismo pedido en vuelo.
    fn fallback(&self, addr: SocketAddr, id: Hash48) -> Vec<Action> {
        self.stats.fallback.fetch_add(1, Ordering::Relaxed);
        vec![Action::Send(
            addr,
            Message::GetData(vec![(InvKind::Block, id)]),
        )]
    }

    fn on_checkpoint(
        &mut self,
        chain: &mut Chain,
        addr: SocketAddr,
        cp: &Checkpoint,
        now_unix: u64,
    ) -> Vec<Action> {
        let params = chain.params();
        if params.checkpoint_threshold == 0 {
            return Vec::new(); // red sin checkpoints (regtest)
        }
        let known = chain.has_checkpoint(cp.height, &cp.block_id);
        let expired = chain.height() >= cp.height.saturating_add(params.checkpoint_validity);
        if known || expired {
            if let Some(p) = self.peers.get_mut(&addr) {
                p.checkpoint = p.checkpoint.max(Some(cp.height));
            }
            return Vec::new();
        }
        if !checkpoint::plausible(cp, params) {
            return vec![Action::Punish(
                addr,
                "checkpoint sin custodios suficientes".into(),
            )];
        }
        match chain.add_checkpoint(cp, now_unix) {
            Ok(true) => {
                info!(height = cp.height, id = %cp.block_id, "checkpoint nuevo");
                if let Some(p) = self.peers.get_mut(&addr) {
                    p.checkpoint = p.checkpoint.max(Some(cp.height));
                }
                Vec::new()
            }
            Ok(false) => vec![Action::Punish(
                addr,
                "checkpoint con firmas inválidas".into(),
            )],
            Err(e) => {
                warn!("no se pudo guardar el checkpoint: {e}");
                Vec::new()
            }
        }
    }

    /// Manda el checkpoint vigente más alto a cada par que no lo tenga.
    pub fn announce_checkpoint(&mut self, chain: &Chain) -> Vec<Action> {
        let Some(h) = chain.latest_checkpoint_height() else {
            return Vec::new();
        };
        if self.peers.values().all(|p| p.checkpoint >= Some(h)) {
            return Vec::new();
        }
        let Some(cp) = chain.latest_checkpoint() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (addr, p) in &mut self.peers {
            if p.checkpoint < Some(h) {
                p.checkpoint = Some(h);
                out.push(Action::Send(
                    *addr,
                    Message::Checkpoint(Box::new(cp.clone())),
                ));
            }
        }
        out
    }

    fn set_best_known(chain: &Chain, p: &mut Peer, id: Hash48) {
        let Some(new) = chain.entry(&id) else {
            return;
        };
        let better = p
            .best_known
            .and_then(|b| chain.entry(&b))
            .is_none_or(|b| new.chainwork > b.chainwork);
        if better {
            p.best_known = Some(id);
        }
    }

    /// Hora futura para el reloj local: no es falta del par (puede ser nuestro reloj).
    fn is_future(e: &ChainError) -> bool {
        matches!(e, ChainError::Invalid(BlockError::TimeTooNew))
    }

    /// Lo deja para más tarde: sin castigo, se le vuelven a pedir los encabezados en
    /// [`FUTURE_RETRY`].
    fn defer_future(peer: &mut Peer, addr: SocketAddr, now: Instant) {
        debug!(%addr, "encabezado con hora futura para el reloj local; se reintenta");
        peer.presync = None;
        peer.retry_headers = Some(now + FUTURE_RETRY);
    }

    fn punish_for(addr: SocketAddr, e: &ChainError) -> Option<Action> {
        match e {
            ChainError::Invalid(BlockError::TimeTooNew) => None,
            ChainError::Invalid(BlockError::BadMerkle | BlockError::CoinbaseWitness) => {
                Some(Action::Disconnect(addr, "bloque alterado".into()))
            }
            ChainError::Invalid(_)
            | ChainError::Checkpoint
            | ChainError::KnownInvalid
            | ChainError::FailedAncestor => Some(Action::Punish(addr, e.to_string())),
            ChainError::Orphan => Some(Action::Disconnect(addr, "encabezado huérfano".into())),
            _ => None,
        }
    }

    fn on_headers(
        &mut self,
        chain: &mut Chain,
        addr: SocketAddr,
        v: Vec<HeaderEntry>,
        now_unix: u64,
        now: Instant,
    ) -> Vec<Action> {
        let Some(peer) = self.peers.get_mut(&addr) else {
            return Vec::new();
        };
        peer.headers_asked = None;
        // Presincronización en curso con este par.
        if let Some(ps) = peer.presync.as_mut() {
            let step = ps.process(chain, &v, now_unix);
            return match step {
                Step::More(loc) => {
                    peer.headers_asked = Some(now);
                    vec![Action::Send(addr, Message::GetHeaders(loc))]
                }
                Step::LowWork => {
                    debug!(%addr, "cadena del par sin el trabajo mínimo; no se guarda");
                    peer.presync = None;
                    Vec::new()
                }
                Step::Invalid(why) => {
                    peer.presync = None;
                    vec![Action::Punish(addr, why.into())]
                }
                Step::Future => {
                    Self::defer_future(peer, addr, now);
                    Vec::new()
                }
                Step::Release(hs, more) => {
                    let mut out = Vec::new();
                    for h in &hs {
                        match chain.accept_header(&h.header, h.aux_pow.as_ref(), now_unix) {
                            Ok(id) => Self::set_best_known(chain, peer, id),
                            Err(e) if Self::is_future(&e) => {
                                Self::defer_future(peer, addr, now);
                                return out;
                            }
                            Err(e) => {
                                peer.presync = None;
                                out.extend(Self::punish_for(addr, &e));
                                return out;
                            }
                        }
                    }
                    match more {
                        Some(loc) => {
                            peer.headers_asked = Some(now);
                            out.push(Action::Send(addr, Message::GetHeaders(loc)));
                        }
                        None => {
                            peer.presync = None;
                            peer.reask = false;
                            info!(%addr, n = chain.index().len(), "presincronización completa");
                            out.extend(self.ask_headers(chain, addr, now));
                        }
                    }
                    out
                }
            };
        }
        let Some(first) = v.first() else {
            // No tiene nada más: no se le vuelve a preguntar hasta que anuncie algo, y en la
            // sincronización inicial el turno pasa a otro par.
            peer.headers_done = true;
            if std::mem::take(&mut peer.reask) {
                peer.headers_done = false;
                return self.ask_headers(chain, addr, now);
            }
            if self.headers_peer == Some(addr) {
                self.headers_peer = None;
            }
            return self.next_headers_peer(chain, now);
        };
        // Encadenamiento interno.
        let mut prev = ids::block_id(&first.header);
        for h in v.iter().skip(1) {
            if h.header.prev_block != prev {
                return vec![Action::Punish(addr, "encabezados que no encadenan".into())];
            }
            prev = ids::block_id(&h.header);
        }
        let Some(parent) = chain.entry(&first.header.prev_block) else {
            peer.unconnecting += 1;
            if peer.unconnecting > MAX_UNCONNECTING {
                return vec![Action::Disconnect(
                    addr,
                    "encabezados que no conectan".into(),
                )];
            }
            return self.ask_headers(chain, addr, now);
        };
        peer.unconnecting = 0;
        if parent.failed() {
            return vec![Action::Punish(
                addr,
                "desciende de un bloque inválido".into(),
            )];
        }
        // ¿Alcanza el trabajo mínimo? Si no, presincronizar (sin guardar nada).
        let min = chain.params().min_chainwork;
        let batch_work = v.iter().fold(parent.chainwork, |w, h| {
            w.saturating_add(header_work(&h.header))
        });
        if parent.chainwork < min && batch_work < min {
            if v.len() < MAX_HEADERS {
                debug!(%addr, "cadena corta con poco trabajo; se ignora");
                return Vec::new();
            }
            let Some(mut ps) = Presync::new(chain, &first.header.prev_block, now_unix) else {
                return Vec::new();
            };
            let step = ps.process(chain, &v, now_unix);
            peer.presync = Some(ps);
            return match step {
                Step::More(loc) => {
                    peer.headers_asked = Some(now);
                    vec![Action::Send(addr, Message::GetHeaders(loc))]
                }
                Step::Invalid(why) => {
                    peer.presync = None;
                    vec![Action::Punish(addr, why.into())]
                }
                Step::Future => {
                    Self::defer_future(peer, addr, now);
                    Vec::new()
                }
                _ => {
                    peer.presync = None;
                    Vec::new()
                }
            };
        }
        let mut last = None;
        for h in &v {
            match chain.accept_header(&h.header, h.aux_pow.as_ref(), now_unix) {
                Ok(id) => last = Some(id),
                Err(e) if Self::is_future(&e) => {
                    // Lo anterior del lote quedó guardado.
                    if let Some(id) = last {
                        Self::set_best_known(chain, peer, id);
                    }
                    Self::defer_future(peer, addr, now);
                    return Vec::new();
                }
                Err(e) => return Self::punish_for(addr, &e).into_iter().collect(),
            }
        }
        if let Some(id) = last {
            Self::set_best_known(chain, peer, id);
        }
        if v.len() == MAX_HEADERS {
            if let Some(id) = last {
                peer.headers_asked = Some(now);
                return vec![Action::Send(
                    addr,
                    Message::GetHeaders(chain.index().locator(&id, MAX_LOCATOR)),
                )];
            }
        } else {
            // Este par ya nos dio todo lo que tenía (salvo que haya anunciado algo después).
            peer.headers_done = true;
            if std::mem::take(&mut peer.reask) {
                peer.headers_done = false;
                return self.ask_headers(chain, addr, now);
            }
            if self.headers_peer == Some(addr) {
                self.headers_peer = None;
                return self.next_headers_peer(chain, now);
            }
        }
        Vec::new()
    }

    fn on_block(
        &mut self,
        chain: &mut Chain,
        addr: SocketAddr,
        b: &Block,
        now_unix: u64,
    ) -> Vec<Action> {
        let id = ids::block_id(&b.header);
        let requested = self.flights.get(&id).is_some_and(|f| f.peer == addr);
        if requested {
            self.flights.remove(&id);
            // Si estaba a medias como compacto (el par mandó el bloque completo en vez de las
            // transacciones que faltaban), ya no hace falta.
            if self.partials.get(&id).is_some_and(|(a, _)| *a == addr) {
                self.partials.remove(&id);
            }
            if let Some(p) = self.peers.get_mut(&addr) {
                p.in_flight = p.in_flight.saturating_sub(1);
            }
        } else {
            // Sin pedirlo: solo si trae más trabajo que la punta (si no, llenaría el disco gratis).
            let tip_work = chain.tip().map(|t| t.chainwork).unwrap_or_default();
            let more_work = chain
                .entry(&b.header.prev_block)
                .is_some_and(|p| p.chainwork.saturating_add(header_work(&b.header)) > tip_work);
            if !more_work {
                return Vec::new();
            }
        }
        if chain.entry(&id).is_some_and(|e| e.has(status::HAVE_DATA)) {
            return Vec::new();
        }
        let old_tip = chain.tip().map(|t| t.id);
        let mut out = Vec::new();
        match chain.accept_block(b, now_unix) {
            Ok(_) => {
                if let Some(p) = self.peers.get_mut(&addr) {
                    Self::set_best_known(chain, p, id);
                }
            }
            Err(e) => {
                if Self::is_future(&e)
                    && let Some(p) = self.peers.get_mut(&addr)
                {
                    // Llega también por bloques compactos, sin el `Instant` del bucle.
                    Self::defer_future(p, addr, Instant::now());
                }
                out.extend(Self::punish_for(addr, &e));
                return out;
            }
        }
        match chain.activate_best_chain(now_unix) {
            Ok(_) => {}
            Err(e) => warn!("activación: {e}"),
        }
        if chain.tip().map(|t| t.id) != old_tip {
            // La ventana avanzó: el plazo de atasco baja de a poco.
            self.stall = self.stall.mul_f64(0.85).max(self.cfg.stall_min);
        }
        out
    }

    /// Anota un `notfound` de `p` para el bloque `id` que se le había pedido: no se le vuelve a
    /// pedir hasta pasado el plazo, que crece con cada `notfound` suyo de ese bloque. No borra
    /// ninguna otra entrada: el sitio lo reserva [`Sync::request_blocks`] antes de pedir.
    fn note_notfound(p: &mut Peer, id: Hash48, now: Instant) {
        let veces = p.notfound.get(&id).map_or(0, |(_, n)| *n);
        let espera = NOTFOUND_RETRY_MIN
            .saturating_mul(1u32 << veces.min(16))
            .min(NOTFOUND_RETRY_MAX);
        p.notfound
            .insert(id, (now + espera, veces.saturating_add(1)));
    }

    /// Pide bloques a los pares con cupo, dentro de la ventana.
    fn request_blocks(&mut self, chain: &Chain, now: Instant) -> Vec<Action> {
        let Some(tip) = chain.tip() else {
            return Vec::new();
        };
        let max_h = tip.height.saturating_add(self.cfg.window);
        let est = quantic_consensus::blocksize::limits(&[], chain.params())
            .0
            .max(1);
        let budget = (self.cfg.max_inflight_bytes / est) as usize;
        let mut out = Vec::new();
        // Los `notfound` de bloques que ya están (o que ya no se conocen) no hacen falta, ni los
        // que vencieron hace rato sin que se volviera a pedir el bloque. Uno con el plazo
        // vigente no se borra nunca.
        for p in self.peers.values_mut() {
            p.notfound.retain(|id, (t, _)| {
                chain.entry(id).is_some_and(|e| !e.has(status::HAVE_DATA))
                    && now.saturating_duration_since(*t) <= NOTFOUND_FORGET
            });
        }
        let tope_nf = usize::try_from(self.cfg.window).unwrap_or(usize::MAX);
        let mut addrs: Vec<SocketAddr> = self.peers.keys().copied().collect();
        addrs.sort_by_key(|a| self.peers.get(a).map_or(0, |p| p.in_flight));
        for addr in addrs {
            let Some(peer) = self.peers.get(&addr) else {
                continue;
            };
            let free = self.cfg.per_peer.saturating_sub(peer.in_flight);
            let room = budget.saturating_sub(self.flights.len());
            if free == 0 || room == 0 || peer.presync.is_some() {
                continue;
            }
            let Some(best) = peer.best_known.and_then(|b| chain.entry(&b)) else {
                continue;
            };
            if best.chainwork <= tip.chainwork || best.failed() {
                continue;
            }
            let Some(fork) = chain.index().find_fork(&tip.id, &best.id) else {
                continue;
            };
            // Sitio en su registro de `notfound` para los bloques que todavía no tiene anotados:
            // cada uno que se le pida puede volver con `notfound`, igual que los que ya están en
            // vuelo con él. Con el registro lleno, solo se le vuelven a pedir los anotados.
            let en_vuelo_sin_nota = self
                .flights
                .iter()
                .filter(|(id, f)| f.peer == addr && !peer.notfound.contains_key(*id))
                .count();
            let mut sitio = tope_nf
                .saturating_sub(peer.notfound.len())
                .saturating_sub(en_vuelo_sin_nota);
            let mut ids = Vec::new();
            for h in fork.height + 1..=best.height.min(max_h) {
                if ids.len() >= free.min(room) {
                    break;
                }
                let Some(e) = chain.index().ancestor(&best.id, h) else {
                    break;
                };
                if e.failed() {
                    break;
                }
                if e.has(status::HAVE_DATA) || self.flights.contains_key(&e.id) {
                    continue;
                }
                // Nos respondió `notfound` hace poco: lo pide otro par, o este más tarde.
                if peer.notfound.get(&e.id).is_some_and(|(t, _)| now < *t) {
                    continue;
                }
                // A un nodo podado no se le piden bloques que ya pudo haber borrado.
                if peer.limited && best.height.saturating_sub(h) >= MIN_BLOCKS_TO_KEEP {
                    continue;
                }
                if !peer.notfound.contains_key(&e.id) {
                    if sitio == 0 {
                        continue;
                    }
                    sitio -= 1;
                }
                ids.push(e.id);
            }
            if ids.is_empty() {
                continue;
            }
            for id in &ids {
                self.flights.insert(
                    *id,
                    Flight {
                        peer: addr,
                        since: now,
                    },
                );
            }
            if let Some(p) = self.peers.get_mut(&addr) {
                p.in_flight += ids.len();
            }
            let compact_until = tip.height.saturating_add(COMPACT_AHEAD);
            let items = ids
                .into_iter()
                .map(|i| {
                    let near = chain.entry(&i).is_some_and(|e| e.height <= compact_until);
                    let k = if !self.ibd && near {
                        InvKind::CmpctBlock
                    } else {
                        InvKind::Block
                    };
                    (k, i)
                })
                .collect();
            out.push(Action::Send(addr, Message::GetData(items)));
        }
        out
    }

    /// Revisión periódica: plazos, atascos y nuevos pedidos.
    pub fn tick(&mut self, chain: &Chain, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        let downloading = self.peers.values().filter(|p| p.in_flight > 0).count() as f64;
        let spacing = Duration::from_secs(chain.params().target_spacing);
        let timeout = spacing.mul_f64(1.0 + 0.5 * downloading);
        let mut slow: Vec<SocketAddr> = self
            .flights
            .values()
            .filter(|f| now.duration_since(f.since) > timeout)
            .map(|f| f.peer)
            .collect();
        // Ventana trabada: el siguiente bloque que falta está en vuelo y nadie más puede pedir.
        if let Some(staller) = self.staller(chain, now) {
            slow.push(staller);
            self.stall = (self.stall * 2).min(self.cfg.stall_max);
        }
        for (addr, p) in &self.peers {
            if p.headers_asked
                .is_some_and(|t| now.duration_since(t) > self.cfg.headers_timeout)
            {
                slow.push(*addr);
            }
        }
        // El par de encabezados de la sincronización inicial no contesta a tiempo: el turno
        // pasa a otro. Sin castigo; si al final contesta, lo que mande se procesa igual (y el
        // corte por `headers_timeout` de arriba sigue valiendo).
        if self.ibd
            && let Some(h) = self.headers_peer
            && self.peers.get(&h).is_none_or(|p| {
                p.headers_asked
                    .is_some_and(|t| now.duration_since(t) > self.cfg.headers_switch)
            })
        {
            debug!(addr = %h, "el par de encabezados no contesta; se pasa a otro");
            if let Some(p) = self.peers.get_mut(&h) {
                p.headers_done = true;
            }
            self.headers_peer = None;
        }
        slow.sort();
        slow.dedup();
        for addr in slow {
            out.push(Action::Disconnect(addr, "lento o atascado".into()));
            self.on_disconnect(addr);
        }
        // Encabezados con hora futura: ya pasó el plazo, se vuelven a pedir.
        let due: Vec<SocketAddr> = self
            .peers
            .iter()
            .filter(|(_, p)| p.retry_headers.is_some_and(|t| now >= t))
            .map(|(a, _)| *a)
            .collect();
        for addr in due {
            if let Some(p) = self.peers.get_mut(&addr) {
                p.retry_headers = None;
                p.headers_done = false;
            }
            out.extend(self.ask_headers(chain, addr, now));
        }
        out.extend(self.next_headers_peer(chain, now));
        out.extend(self.request_blocks(chain, now));
        out
    }

    fn staller(&self, chain: &Chain, now: Instant) -> Option<SocketAddr> {
        let tip = chain.tip()?;
        // El próximo bloque de la mejor rama que estamos bajando.
        let (next_id, next) = self
            .flights
            .iter()
            .filter_map(|(id, f)| chain.entry(id).map(|e| (e.height, *id, *f)))
            .filter(|(h, _, _)| *h == tip.height + 1)
            .map(|(_, id, f)| (id, f))
            .next()?;
        if now.duration_since(next.since) <= self.stall {
            return None;
        }
        // ¿Hay otro par con cupo que no puede pedir nada porque la ventana está llena?
        let window_full = self
            .flights
            .values()
            .filter(|f| f.peer != next.peer)
            .count()
            > 0
            || self.peers.len() > 1;
        // Solo cuenta un par que podría dar ESE bloque: su cadena conocida lo contiene. Un par
        // atrasado (o en otra rama) no puede reemplazar al lento, y cortar a la única fuente útil
        // solo frena la descarga hasta que vuelva a conectarse.
        let blocked = self.peers.iter().any(|(a, p)| {
            *a != next.peer
                && p.in_flight < self.cfg.per_peer
                && p.best_known.is_some_and(|b| {
                    chain
                        .index()
                        .ancestor(&b, tip.height + 1)
                        .is_some_and(|e| e.id == next_id)
                })
        });
        (window_full && blocked && self.window_exhausted(chain)).then_some(next.peer)
    }

    fn window_exhausted(&self, chain: &Chain) -> bool {
        let Some(tip) = chain.tip() else {
            return false;
        };
        let max_h = tip.height.saturating_add(self.cfg.window);
        let Some(best) = chain.best_header() else {
            return false;
        };
        let Some(fork) = chain.index().find_fork(&tip.id, &best.id) else {
            return false;
        };
        (fork.height + 1..=best.height.min(max_h)).all(|h| {
            chain
                .index()
                .ancestor(&best.id, h)
                .is_some_and(|e| e.has(status::HAVE_DATA) || self.flights.contains_key(&e.id))
        })
    }

    /// Fuera de IBD, anuncia a cada par la punta si todavía no sabe que la tenemos: con
    /// `headers` si son ≤ 8 bloques y lo pidió, si no con `inv`. Se decide por par (lo que nos
    /// dio y lo que le dimos), así que una punta que ya existía al arrancar, o al conectarse el
    /// par, se anuncia igual.
    pub fn announce(&mut self, chain: &Chain, now_unix: u64) -> Vec<Action> {
        self.ibd = chain.is_ibd(now_unix);
        let Some(tip) = chain.tip() else {
            return Vec::new();
        };
        if self.ibd {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (addr, p) in &mut self.peers {
            // Lo de siempre: ya le dijimos esta punta, o nos la dio él.
            if p.best_sent == Some(tip.id) || p.best_known == Some(tip.id) {
                continue;
            }
            // Lo más alto que sabe que tenemos (o que tiene él), si está en nuestro índice.
            let known = [p.best_known, p.best_sent]
                .into_iter()
                .flatten()
                .filter_map(|id| chain.entry(&id))
                .max_by_key(|e| e.chainwork);
            let knows = known.is_some_and(|k| {
                chain
                    .index()
                    .ancestor(&k.id, tip.height)
                    .is_some_and(|a| a.id == tip.id)
            });
            p.best_sent = Some(tip.id);
            if knows {
                continue;
            }
            // Bloques de la cadena activa que no sabe que tenemos. Sin nada conocido, desde el
            // génesis (lo comparten todos los nodos de la red).
            let from = known
                .and_then(|k| chain.index().find_fork(&tip.id, &k.id))
                .map_or(1, |f| f.height + 1);
            if from > tip.height {
                continue;
            }
            let n = (tip.height - from + 1) as usize;
            if p.send_headers && n <= MAX_ANNOUNCE_HEADERS {
                let hs: Vec<HeaderEntry> = (from..=tip.height)
                    .filter_map(|h| chain.hash_at(h))
                    .filter_map(|id| {
                        let e = chain.entry(&id)?;
                        Some(entry(&e.header, chain.aux_pow(&id).ok().flatten()))
                    })
                    .collect();
                out.push(Action::Send(*addr, Message::Headers(hs)));
            } else {
                out.push(Action::Send(
                    *addr,
                    Message::Inv(vec![(InvKind::Block, tip.id)]),
                ));
            }
        }
        out
    }
}

/// Separa los elementos de `inv`/`getdata`/`notfound` en bloques y transacciones.
type Items = Vec<(InvKind, Hash48)>;

fn split(items: Items) -> (Items, Items) {
    items.into_iter().partition(|(k, _)| *k != InvKind::Tx)
}

/// Lo que comparte el bucle del nodo.
pub struct Shared {
    /// Cadena.
    pub chain: Arc<Mutex<Chain>>,
    /// Mempool.
    pub mempool: Arc<Mutex<Mempool>>,
    /// Gestor de conexiones.
    pub connman: Arc<ConnMan>,
    /// Contadores de bloques compactos.
    pub compact: Arc<CompactStats>,
    /// Punta publicada para `blocknotify` y `waitfor*`.
    pub avisos: Arc<crate::avisos::Avisos>,
}

/// Bucle del nodo: sincronización de bloques, retransmisión de transacciones y mempool al día
/// con la cadena. `local` recibe los wtxid de transacciones propias ya aceptadas en la mempool
/// (`sendrawtransaction`). Termina cuando se cierra `events`.
pub async fn run(
    shared: Shared,
    mut events: mpsc::Receiver<PeerEvent>,
    mut local: mpsc::Receiver<Hash48>,
    cfg: SyncConfig,
    rcfg: RelayConfig,
) {
    let Shared {
        chain,
        mempool,
        connman,
        compact,
        avisos,
    } = shared;
    let mut sync = Sync::with_stats(cfg, compact);
    let mut relay = TxRelay::new(rcfg);
    let mut senders: HashMap<SocketAddr, mpsc::Sender<Message>> = HashMap::new();
    let mut tick = tokio::time::interval(cfg.tick);
    let mut last_height = None;
    let mut local_open = true;
    // Puntas publicadas (por el RPC al minar, o por este mismo bucle). La que hay al empezar ya
    // se conoce.
    let mut puntas = avisos.subscribe();
    puntas.mark_unchanged();
    let mut puntas_open = true;
    loop {
        let mut racts: Vec<RelayAction> = Vec::new();
        let acts = tokio::select! {
            ev = events.recv() => match ev {
                None => break,
                Some(PeerEvent::Ready { addr, outbound, info, tx_relay, sender, .. }) => {
                    senders.insert(addr, sender);
                    let now = Instant::now();
                    relay.on_ready(addr, outbound, tx_relay, now);
                    sync.on_ready(&chain.lock(), addr, &info, unix_now(), now)
                }
                Some(PeerEvent::Message(addr, m)) => {
                    let now = Instant::now();
                    let mut c = chain.lock();
                    match m {
                        Message::Inv(items) => {
                            let (b, t) = split(items);
                            if !t.is_empty() {
                                racts = relay.on_inv(addr, &t, &mempool.lock(), now);
                            }
                            if b.is_empty() {
                                Vec::new()
                            } else {
                                sync.on_message(&mut c, addr, Message::Inv(b), unix_now(), now)
                            }
                        }
                        Message::GetData(items) => {
                            let (b, t) = split(items);
                            if !t.is_empty() {
                                racts = relay.on_getdata(addr, &t, &mempool.lock());
                            }
                            if b.is_empty() {
                                Vec::new()
                            } else {
                                sync.on_message(&mut c, addr, Message::GetData(b), unix_now(), now)
                            }
                        }
                        Message::NotFound(items) => {
                            let (b, t) = split(items);
                            relay.on_notfound(addr, &t);
                            if b.is_empty() {
                                Vec::new()
                            } else {
                                sync.on_message(&mut c, addr, Message::NotFound(b), unix_now(), now)
                            }
                        }
                        Message::Tx(tx) => {
                            racts = relay.on_tx(addr, *tx, &c, &mut mempool.lock(), now);
                            Vec::new()
                        }
                        Message::CmpctBlock(cb) => {
                            let mp = mempool.lock();
                            sync.on_cmpct(&mut c, &mp, addr, *cb, unix_now())
                        }
                        other => sync.on_message(&mut c, addr, other, unix_now(), now),
                    }
                }
                Some(PeerEvent::Disconnected(addr, _)) => {
                    senders.remove(&addr);
                    sync.on_disconnect(addr);
                    relay.on_disconnect(addr);
                    Vec::new()
                }
            },
            w = local.recv(), if local_open => {
                match w {
                    Some(w) => relay.local(w),
                    None => local_open = false,
                }
                Vec::new()
            }
            r = puntas.changed(), if puntas_open => {
                // Un bloque propio ya conectado (validado y guardado): nada que procesar acá; al
                // final de esta vuelta `announce` lo anuncia a cada par que no lo tenga.
                if r.is_err() {
                    puntas_open = false;
                }
                Vec::new()
            }
            _ = tick.tick() => {
                let now = Instant::now();
                racts = relay.tick(&mempool.lock(), now);
                sync.tick(&chain.lock(), now)
            }
        };
        let (mut acts, height) = {
            let mut c = chain.lock();
            {
                let mut mp = mempool.lock();
                pool::update_mempool(&mut c, &mut mp);
                avisos.despues(&c, &mut mp);
            }
            if cfg.prune_bytes > 0 && c.tip().map(|t| t.height) != last_height {
                match c.prune_to_size(cfg.prune_bytes) {
                    Ok(0) => {}
                    Ok(n) => debug!(n, "bloques podados"),
                    Err(e) => warn!("no se pudo podar: {e}"),
                }
            }
            let mut a = acts;
            a.extend(sync.announce(&c, unix_now()));
            a.extend(sync.announce_checkpoint(&c));
            (a, c.tip().map(|t| t.height))
        };
        if height != last_height {
            last_height = height;
            connman.set_tip(height.unwrap_or(0));
            relay.new_tip();
        }
        let send = |addr: SocketAddr, m: Message| {
            if let Some(s) = senders.get(&addr)
                && s.try_send(m).is_err()
            {
                debug!(%addr, "cola de salida llena; se corta");
                connman.disconnect(addr);
            }
        };
        for a in acts.drain(..) {
            match a {
                Action::Send(addr, m) => send(addr, m),
                Action::Disconnect(addr, why) => {
                    debug!(%addr, %why, "se corta");
                    connman.disconnect(addr);
                }
                Action::Punish(addr, why) => connman.punish(addr, &why),
            }
        }
        for a in racts {
            match a {
                RelayAction::Send(addr, m) => send(addr, m),
                RelayAction::Misbehave(addr, why) => {
                    connman.misbehave(addr, Misbehavior::InvalidTx, &why);
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use quantic_consensus::ChainParams;
    use quantic_storage::MemoryStore;

    use super::*;

    const T0: u64 = quantic_consensus::genesis::REGTEST_GENESIS_TIME;
    const NOW: u64 = T0 + 1_000_000;

    fn chain() -> Chain {
        Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap()
    }

    /// Cadena fuente con `n` bloques.
    fn source(n: u64) -> (Chain, Vec<Block>) {
        let mut c = chain();
        let mut blocks = Vec::new();
        for i in 1..=n {
            let b = c.mine_regtest_block(Hash48([1; 48]), T0 + i).unwrap();
            c.process_block(&b, NOW).unwrap();
            blocks.push(b);
        }
        (c, blocks)
    }

    fn info() -> PeerInfo {
        PeerInfo {
            version: quantic_p2p::message::PROTOCOL_VERSION,
            services: 1,
            start_height: 0,
            timestamp: NOW,
            addr_from: addr(9),
            relay: true,
        }
    }

    fn addr(n: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 10_000 + n))
    }

    fn headers(blocks: &[Block]) -> Message {
        Message::Headers(blocks.iter().map(|b| entry(&b.header, None)).collect())
    }

    fn getdata(acts: &[Action]) -> Vec<(SocketAddr, Vec<Hash48>)> {
        acts.iter()
            .filter_map(|a| match a {
                Action::Send(to, Message::GetData(v)) => {
                    Some((*to, v.iter().map(|(_, id)| *id).collect()))
                }
                _ => None,
            })
            .collect()
    }

    fn heights(c: &Chain, ids: &[Hash48]) -> Vec<u64> {
        ids.iter().map(|id| c.entry(id).unwrap().height).collect()
    }

    fn sends_to(acts: &[Action], to: SocketAddr) -> Vec<&Message> {
        acts.iter()
            .filter_map(|a| match a {
                Action::Send(t, m) if *t == to => Some(m),
                _ => None,
            })
            .collect()
    }

    fn asks_headers(acts: &[Action], to: SocketAddr) -> bool {
        sends_to(acts, to)
            .iter()
            .any(|m| matches!(m, Message::GetHeaders(_)))
    }

    /// La carrera de la prueba de 3 nodos, sin azar: en la sincronización inicial, un par que
    /// se conecta mientras esperamos a otro recibe el turno cuando el primero contesta vacío.
    #[test]
    fn ibd_pasa_el_turno_de_encabezados_cuando_el_par_contesta_vacio() {
        let (_, blocks) = source(110);
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        let t = Instant::now();
        let (vacio, lleno) = (addr(1), addr(2));
        assert!(asks_headers(&s.on_ready(&c, vacio, &info(), NOW, t), vacio));
        // Llega el segundo mientras esperamos al primero: no se le pregunta todavía.
        assert!(!asks_headers(
            &s.on_ready(&c, lleno, &info(), NOW, t),
            lleno
        ));
        assert!(!asks_headers(&s.tick(&c, t), lleno));
        // El primero no tiene nada: el turno pasa al segundo.
        let acts = s.on_message(&mut c, vacio, Message::Headers(vec![]), NOW, t);
        assert!(
            asks_headers(&acts, lleno),
            "sin esto el nodo se queda parado"
        );
        s.on_message(&mut c, lleno, headers(&blocks), NOW, t);
        assert_eq!(c.best_header().unwrap().height, 110);
        // Al que contestó vacío no se le vuelve a preguntar en los ticks...
        assert!(!asks_headers(&s.tick(&c, t), vacio));
        // ...hasta que anuncia algo nuevo.
        let nuevo = Hash48([0xee; 48]);
        let acts = s.on_message(
            &mut c,
            vacio,
            Message::Inv(vec![(InvKind::Block, nuevo)]),
            NOW,
            t,
        );
        assert!(asks_headers(&acts, vacio));
    }

    /// Un anuncio mientras esperamos encabezados de ese par no dispara otro `getheaders`: la
    /// respuesta duplicada caería en la presincronización, no encadenaría y castigaría al par.
    /// Se vuelve a pedir cuando llega la respuesta.
    #[test]
    fn un_solo_getheaders_en_curso_por_par() {
        let (_, blocks) = source(5);
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        let t = Instant::now();
        let a = addr(1);
        assert!(asks_headers(&s.on_ready(&c, a, &info(), NOW, t), a));
        let inv = Message::Inv(vec![(InvKind::Block, ids::block_id(&blocks[4].header))]);
        assert!(!asks_headers(&s.on_message(&mut c, a, inv, NOW, t), a));
        // Llega la respuesta (vieja: 3 de 5): como anunció algo después, se le vuelve a pedir.
        let acts = s.on_message(&mut c, a, headers(&blocks[..3]), NOW, t);
        assert!(asks_headers(&acts, a));
        let acts = s.on_message(&mut c, a, headers(&blocks[3..]), NOW, t);
        assert!(!asks_headers(&acts, a));
        assert_eq!(c.best_header().unwrap().height, 5);
    }

    #[test]
    fn ibd_par_de_encabezados_que_no_contesta_se_reemplaza_sin_castigo() {
        let (_, blocks) = source(20);
        let mut c = chain();
        let cfg = SyncConfig::default();
        let mut s = Sync::new(cfg);
        let t = Instant::now();
        let (mudo, otro) = (addr(1), addr(2));
        s.on_ready(&c, mudo, &info(), NOW, t);
        s.on_ready(&c, otro, &info(), NOW, t);
        // Antes del plazo, se espera.
        assert!(!asks_headers(&s.tick(&c, t + cfg.headers_switch / 2), otro));
        let acts = s.tick(&c, t + cfg.headers_switch + Duration::from_secs(1));
        assert!(asks_headers(&acts, otro));
        assert!(
            !acts.iter().any(|a| matches!(a,
                Action::Punish(x, _) | Action::Disconnect(x, _) if *x == mudo)),
            "estar lento no es mala conducta: {acts:?}"
        );
        // Si al final contesta, se procesa igual.
        s.on_message(&mut c, mudo, headers(&blocks), NOW, t);
        assert_eq!(c.best_header().unwrap().height, 20);
        // Sin otro par, el que se desconecta deja el turno libre para el siguiente que llegue.
        s.on_disconnect(otro);
        s.on_disconnect(mudo);
        let tercero = addr(3);
        assert!(asks_headers(
            &s.on_ready(&c, tercero, &info(), NOW, t),
            tercero
        ));
    }

    /// Una punta que ya existía cuando arrancó la sincronización (o cuando se conectó el par)
    /// se anuncia igual: antes se tomaba como punto de partida y no se anunciaba nunca.
    #[test]
    fn anuncia_por_par_lo_que_no_sabe_aunque_la_punta_sea_vieja() {
        let mut c = chain();
        let now = unix_now();
        for i in 0..110u64 {
            let b = c
                .mine_regtest_block(Hash48([1; 48]), now - 110 + i)
                .unwrap();
            c.process_block(&b, now).unwrap();
        }
        assert!(!c.is_ibd(now));
        let tip = c.tip().unwrap().id;
        let mut s = Sync::new(SyncConfig::default());
        let t = Instant::now();
        let (nuevo, al_dia) = (addr(1), addr(2));
        s.on_ready(&c, nuevo, &info(), now, t);
        s.on_ready(&c, al_dia, &info(), now, t);
        s.on_message(&mut c, al_dia, Message::SendHeaders, now, t);
        // `al_dia` nos pide encabezados y le servimos todos: ya sabe que tenemos la punta.
        let desde = c.index().locator(&c.hash_at(0).unwrap(), MAX_LOCATOR);
        s.on_message(&mut c, al_dia, Message::GetHeaders(desde), now, t);
        let acts = s.announce(&c, now);
        assert_eq!(
            sends_to(&acts, nuevo),
            vec![&Message::Inv(vec![(InvKind::Block, tip)])],
            "la punta de antes de arrancar se anuncia al par nuevo"
        );
        assert!(sends_to(&acts, al_dia).is_empty(), "{acts:?}");
        // Una sola vez.
        assert!(s.announce(&c, now).is_empty());
        // Tres bloques más: a quien pidió `sendheaders`, los tres encabezados.
        for i in 0..3u64 {
            let b = c.mine_regtest_block(Hash48([1; 48]), now + i).unwrap();
            c.process_block(&b, now + 3).unwrap();
        }
        let acts = s.announce(&c, now + 3);
        match sends_to(&acts, al_dia).as_slice() {
            [Message::Headers(v)] => assert_eq!(v.len(), 3),
            other => panic!("se esperaban 3 encabezados: {other:?}"),
        }
        assert!(matches!(
            sends_to(&acts, nuevo).as_slice(),
            [Message::Inv(_)]
        ));
    }

    #[test]
    fn dieciseis_por_par_y_ventana_de_1024() {
        let (_, blocks) = source(1_100);
        let t = Instant::now();
        // Cupo normal: 16.
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&c, addr(1), &info(), NOW, t);
        let acts = s.on_message(&mut c, addr(1), headers(&blocks), NOW, t);
        let gd = getdata(&acts);
        assert_eq!(gd.len(), 1);
        assert_eq!(heights(&c, &gd[0].1), (1..=16).collect::<Vec<_>>());
        // Sin tope por par ni de bytes: la ventana corta en 1024.
        let mut c = chain();
        let mut s = Sync::new(SyncConfig {
            per_peer: 5_000,
            max_inflight_bytes: u64::MAX,
            ..SyncConfig::default()
        });
        s.on_ready(&c, addr(1), &info(), NOW, t);
        let acts = s.on_message(&mut c, addr(1), headers(&blocks), NOW, t);
        let ids = &getdata(&acts)[0].1;
        assert_eq!(ids.len(), 1_024);
        assert_eq!(*heights(&c, ids).last().unwrap(), 1_024);
    }

    /// A un par podado (`NODE_NETWORK_LIMITED`) no se le piden bloques que ya pudo borrar: los
    /// que están a 1.440 o más de su mejor bloque.
    #[test]
    fn a_un_par_podado_no_se_le_piden_bloques_viejos() {
        let (_, blocks) = source(MIN_BLOCKS_TO_KEEP + 60);
        let t = Instant::now();
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        let podado = PeerInfo {
            services: quantic_p2p::peer::NODE_NETWORK_LIMITED,
            ..info()
        };
        s.on_ready(&c, addr(1), &podado, NOW, t);
        let acts = s.on_message(&mut c, addr(1), headers(&blocks), NOW, t);
        let gd = getdata(&acts);
        assert_eq!(gd.len(), 1);
        assert_eq!(heights(&c, &gd[0].1), (61..=76).collect::<Vec<_>>());
        // Un nodo completo sí los sirve: se le piden desde el 1.
        s.on_ready(&c, addr(2), &info(), NOW, t);
        let acts = s.on_message(&mut c, addr(2), headers(&blocks), NOW, t);
        assert_eq!(
            heights(&c, &getdata(&acts)[0].1),
            (1..=16).collect::<Vec<_>>()
        );
    }

    #[test]
    fn tope_de_bytes_en_vuelo() {
        let (_, blocks) = source(200);
        let t = Instant::now();
        let mut c = chain();
        // 256 MiB / 4.000.000 B (límite mínimo de bloque, el peor caso) = 67 en vuelo entre
        // todos los pares.
        let mut s = Sync::new(SyncConfig {
            per_peer: 1_000,
            ..SyncConfig::default()
        });
        for p in 1..=3 {
            s.on_ready(&c, addr(p), &info(), NOW, t);
            s.on_message(&mut c, addr(p), headers(&blocks), NOW, t);
        }
        assert_eq!(s.in_flight(), (256 * 1024 * 1024 / 4_000_000) as usize);
    }

    /// Regresión: con un solo par que tiene los bloques, ese par no se corta por "atascado"
    /// aunque la ventana esté llena y haya otro par libre. El otro no tiene el bloque que falta
    /// (su cadena conocida termina antes), así que no puede servirlo: cortar a la única fuente
    /// útil solo detiene la descarga hasta que vuelva a conectarse.
    #[test]
    fn no_se_corta_a_la_unica_fuente_util_aunque_la_ventana_este_llena() {
        let (_, blocks) = source(10);
        let t = Instant::now();
        let mut c = chain();
        let cfg = SyncConfig {
            window: 4,
            per_peer: 4,
            stall_min: Duration::from_millis(100),
            ..SyncConfig::default()
        };
        let mut s = Sync::new(cfg);
        let fuente = addr(1);
        let atrasado = addr(2);
        s.on_ready(&c, fuente, &info(), NOW, t);
        s.on_ready(&c, atrasado, &info(), NOW, t);
        // El atrasado solo conoce el bloque 1: tiene un `best_known`, pero no los que faltan.
        s.on_message(&mut c, atrasado, headers(&blocks[..1]), NOW, t);
        s.on_message(&mut c, fuente, headers(&blocks), NOW, t);
        // Llega el 1 (de la fuente): la ventana 2..5 queda toda en vuelo con la fuente.
        s.on_message(
            &mut c,
            fuente,
            Message::Block(Box::new(blocks[0].clone())),
            NOW,
            t,
        );
        assert_eq!(c.tip().unwrap().height, 1);
        assert!(
            s.window_exhausted(&c),
            "la ventana tiene que estar llena para la prueba"
        );
        // Pasa de sobra el plazo de atasco: nadie más puede dar el bloque 2.
        let acts = s.tick(&c, t + Duration::from_secs(5));
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a, Action::Disconnect(x, _) if *x == fuente)),
            "se cortó a la única fuente útil: {acts:?}"
        );
        assert_eq!(
            s.stall_timeout(),
            Duration::from_millis(100),
            "no hubo atasco"
        );
    }

    #[test]
    fn par_que_traba_la_ventana_se_corta_y_el_plazo_se_duplica() {
        let (_, blocks) = source(10);
        let t = Instant::now();
        let mut c = chain();
        let cfg = SyncConfig {
            window: 4,
            per_peer: 2,
            stall_min: Duration::from_millis(100),
            ..SyncConfig::default()
        };
        let mut s = Sync::new(cfg);
        let mut asked = Vec::new();
        for p in [1, 2] {
            s.on_ready(&c, addr(p), &info(), NOW, t);
            asked.extend(getdata(&s.on_message(
                &mut c,
                addr(p),
                headers(&blocks),
                NOW,
                t,
            )));
        }
        let holder_of = |h: u64| {
            asked
                .iter()
                .find(|(_, ids)| heights(&c, ids).contains(&h))
                .map(|(a, _)| *a)
                .unwrap()
        };
        let staller = holder_of(1);
        let other = holder_of(3);
        assert_ne!(staller, other);
        // El otro entrega 3 y 4: la ventana (1..4) queda llena esperando a 1 y 2.
        for b in &blocks[2..4] {
            s.on_message(&mut c, other, Message::Block(Box::new(b.clone())), NOW, t);
        }
        assert!(
            s.tick(&c, t + Duration::from_millis(50)).is_empty(),
            "todavía en plazo"
        );
        let acts = s.tick(&c, t + Duration::from_millis(200));
        assert!(acts.contains(&Action::Disconnect(staller, "lento o atascado".into())));
        assert_eq!(s.stall_timeout(), Duration::from_millis(200));
        // Los bloques 1 y 2 pasan al otro par.
        let again = getdata(&acts);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].0, other);
        assert_eq!(heights(&c, &again[0].1), vec![1, 2]);
    }

    #[test]
    fn pedido_vencido_corta_al_par() {
        let (_, blocks) = source(3);
        let t = Instant::now();
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&c, addr(1), &info(), NOW, t);
        s.on_message(&mut c, addr(1), headers(&blocks), NOW, t);
        // 120 s · (1 + 0,5 · 1 par) = 180 s.
        assert!(s.tick(&c, t + Duration::from_secs(170)).is_empty());
        let acts = s.tick(&c, t + Duration::from_secs(181));
        assert!(acts.contains(&Action::Disconnect(addr(1), "lento o atascado".into())));
        assert_eq!(s.in_flight(), 0);
    }

    #[test]
    fn bloque_no_pedido_con_poco_trabajo_se_ignora() {
        let (_, blocks) = source(3);
        let t = Instant::now();
        let mut c = chain();
        for b in &blocks {
            c.process_block(b, NOW).unwrap();
        }
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&c, addr(1), &info(), NOW, t);
        // Rama de 1 bloque desde el génesis: menos trabajo que la punta (3).
        let (_, other) = {
            let mut o = chain();
            let b = o.mine_regtest_block(Hash48([7; 48]), T0 + 50).unwrap();
            o.process_block(&b, NOW).unwrap();
            (o, vec![b])
        };
        let n = c.index().len();
        s.on_message(
            &mut c,
            addr(1),
            Message::Block(Box::new(other[0].clone())),
            NOW,
            t,
        );
        assert_eq!(c.index().len(), n, "no se guardó");
    }

    #[test]
    fn encabezado_invalido_castiga() {
        let (_, mut blocks) = source(3);
        let t = Instant::now();
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&c, addr(1), &info(), NOW, t);
        blocks[0].header.bits = 0x1d00_ffff;
        let acts = s.on_message(&mut c, addr(1), headers(&blocks[..1]), NOW, t);
        assert!(matches!(acts.first(), Some(Action::Punish(a, _)) if *a == addr(1)));
        // Encabezados que no encadenan entre sí.
        let (_, b2) = source(3);
        let acts = s.on_message(
            &mut c,
            addr(1),
            Message::Headers(vec![entry(&b2[0].header, None), entry(&b2[2].header, None)]),
            NOW,
            t,
        );
        assert!(matches!(acts.first(), Some(Action::Punish(..))));
    }

    /// Un encabezado con hora futura para nuestro reloj no castiga al par (puede ser nuestro
    /// reloj): no se guarda, y pasado `FUTURE_RETRY` se le vuelven a pedir los encabezados.
    /// Con el reloj ya al día, entra. Lo mismo si llega como bloque entero.
    #[test]
    fn hora_futura_no_castiga_y_se_reintenta() {
        let t = Instant::now();
        let mut src = chain();
        let adelanto = quantic_consensus::validation::MAX_FUTURE_SECS + 1;
        let b = src
            .mine_regtest_block(Hash48([1; 48]), NOW + adelanto)
            .unwrap();
        src.process_block(&b, NOW + adelanto).unwrap();
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&c, addr(1), &info(), NOW, t);
        s.on_message(&mut c, addr(1), Message::Headers(Vec::new()), NOW, t);
        let acts = s.on_message(&mut c, addr(1), headers(std::slice::from_ref(&b)), NOW, t);
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a, Action::Punish(..) | Action::Disconnect(..))),
            "{acts:?}"
        );
        let id = ids::block_id(&b.header);
        assert!(c.entry(&id).is_none(), "no se guarda");
        let acts = s.on_message(&mut c, addr(1), Message::Block(Box::new(b.clone())), NOW, t);
        assert!(
            acts.iter().all(|a| !matches!(a, Action::Punish(..))),
            "{acts:?}"
        );
        let pide = |acts: &[Action]| {
            sends_to(acts, addr(1))
                .iter()
                .any(|m| matches!(m, Message::GetHeaders(_)))
        };
        assert!(!pide(
            &s.tick(&c, t + FUTURE_RETRY - Duration::from_secs(1))
        ));
        let acts = s.tick(&c, t + FUTURE_RETRY + Duration::from_secs(1));
        assert!(pide(&acts), "{acts:?}");
        // El par contesta cuando nuestro reloj ya llegó.
        s.on_message(
            &mut c,
            addr(1),
            headers(std::slice::from_ref(&b)),
            NOW + adelanto,
            t + FUTURE_RETRY,
        );
        assert!(c.entry(&id).is_some());
    }

    #[test]
    fn sirve_compacto_solo_lo_reciente_y_getblocktxn_acotado() {
        let (mut src, blocks) = source(20);
        let t = Instant::now();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&src, addr(1), &info(), NOW, t);
        let id = |b: &Block| ids::block_id(&b.header);
        // El último (profundidad 0) va compacto; el 5.º (profundidad 15), completo.
        let items = vec![
            (InvKind::CmpctBlock, id(&blocks[19])),
            (InvKind::CmpctBlock, id(&blocks[4])),
        ];
        let acts = s.on_message(&mut src, addr(1), Message::GetData(items), NOW, t);
        assert!(matches!(&acts[0], Action::Send(_, Message::CmpctBlock(cb))
            if ids::block_id(&cb.header) == id(&blocks[19]) && cb.prefilled.len() == 1));
        assert!(matches!(&acts[1], Action::Send(_, Message::Block(b)) if **b == blocks[4]));
        // getblocktxn: el índice 0 existe; el 1 no (los bloques solo tienen la coinbase).
        let ask = |indexes: Vec<u32>| {
            Message::GetBlockTxn(GetBlockTxn {
                block: id(&blocks[19]),
                indexes,
            })
        };
        let acts = s.on_message(&mut src, addr(1), ask(vec![0]), NOW, t);
        assert!(matches!(&acts[0], Action::Send(_, Message::BlockTxn(bt)) if bt.txs.len() == 1));
        let acts = s.on_message(&mut src, addr(1), ask(vec![0, 1]), NOW, t);
        assert!(matches!(&acts[0], Action::Disconnect(..)));
        // De un bloque viejo, el bloque completo.
        let old = Message::GetBlockTxn(GetBlockTxn {
            block: id(&blocks[4]),
            indexes: vec![0],
        });
        let acts = s.on_message(&mut src, addr(1), old, NOW, t);
        assert!(matches!(&acts[0], Action::Send(_, Message::Block(b)) if **b == blocks[4]));
    }

    #[test]
    fn getblocktxn_de_un_bloque_que_dejo_de_ser_reciente_recibe_el_bloque_completo() {
        // Se sirvió compacto y la punta avanzó más de 10 antes del getblocktxn (una ráfaga):
        // sin respuesta, el que pidió esperaba todo el plazo del vuelo.
        let (mut src, blocks) = source(20);
        let t = Instant::now();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&src, addr(1), &info(), NOW, t);
        let ask = |indexes: Vec<u32>| {
            Message::GetBlockTxn(GetBlockTxn {
                block: ids::block_id(&blocks[4].header),
                indexes,
            })
        };
        let acts = s.on_message(&mut src, addr(1), ask(vec![0]), NOW, t);
        assert!(
            matches!(&acts[..], [Action::Send(a, Message::Block(b))] if *a == addr(1) && **b == blocks[4]),
            "{acts:?}"
        );
        // Los índices se siguen comprobando: fuera del bloque, corta.
        let acts = s.on_message(&mut src, addr(1), ask(vec![0, 1]), NOW, t);
        assert!(matches!(&acts[..], [Action::Disconnect(..)]), "{acts:?}");
        // Un bloque que no tiene: notfound, para que el otro lo pida a otro par.
        let nada = Message::GetBlockTxn(GetBlockTxn {
            block: Hash48([7; 48]),
            indexes: vec![0],
        });
        let acts = s.on_message(&mut src, addr(1), nada, NOW, t);
        assert!(
            matches!(&acts[..], [Action::Send(a, Message::NotFound(v))]
                if *a == addr(1) && *v == vec![(InvKind::Block, Hash48([7; 48]))]),
            "{acts:?}"
        );
    }

    #[test]
    fn compacto_a_medias_se_completa_con_el_bloque_entero() {
        let (_, blocks) = source(3);
        let mut c = chain();
        for b in &blocks[..2] {
            c.process_block(b, NOW).unwrap();
        }
        let mut s = Sync::new(SyncConfig::default());
        let t = Instant::now();
        let ahora = T0 + 10;
        let a = addr(1);
        s.on_ready(&c, a, &info(), ahora, t);
        let pedidos = getdata(&s.on_message(&mut c, a, headers(&blocks), ahora, t));
        assert_eq!(pedidos.len(), 1, "{pedidos:?}");
        assert!(!s.ibd, "la prueba es fuera de IBD");
        // Un compacto al que le falta la coinbase (como si no estuviera en la mempool).
        let id = ids::block_id(&blocks[2].header);
        let mut cb = crate::compact::build(&blocks[2], 7);
        let key = quantic_p2p::compact::ShortIdKey::new(&blocks[2].header, 7);
        cb.prefilled.clear();
        cb.short_ids
            .insert(0, key.short_id(&ids::wtxid(&blocks[2].txs[0])));
        let acts = s.on_cmpct(&mut c, &Mempool::default(), a, cb, ahora);
        assert!(
            matches!(&acts[..], [Action::Send(_, Message::GetBlockTxn(g))] if g.block == id && g.indexes == vec![0]),
            "{acts:?}"
        );
        assert_eq!(s.partials.len(), 1);
        // El par manda el bloque completo (ya no era reciente): se conecta y el compacto a
        // medias se olvida.
        let acts = s.on_message(
            &mut c,
            a,
            Message::Block(Box::new(blocks[2].clone())),
            ahora,
            t,
        );
        assert!(
            acts.iter()
                .all(|x| !matches!(x, Action::Punish(..) | Action::Disconnect(..))),
            "{acts:?}"
        );
        assert_eq!(c.tip().map(|e| e.height), Some(3));
        assert!(s.partials.is_empty());
    }

    #[test]
    fn notfound_borra_el_compacto_a_medias_y_se_acepta_el_de_otro_par() {
        let (_, blocks) = source(3);
        let mut c = chain();
        for b in &blocks[..2] {
            c.process_block(b, NOW).unwrap();
        }
        let mut s = Sync::new(SyncConfig::default());
        let t = Instant::now();
        let ahora = T0 + 10;
        let (a, b) = (addr(1), addr(2));
        s.on_ready(&c, a, &info(), ahora, t);
        s.on_ready(&c, b, &info(), ahora, t);
        let mut pedidos = getdata(&s.on_message(&mut c, a, headers(&blocks), ahora, t));
        pedidos.extend(getdata(&s.on_message(
            &mut c,
            b,
            headers(&blocks),
            ahora,
            t,
        )));
        assert_eq!(pedidos.len(), 1, "{pedidos:?}");
        assert!(!s.ibd, "la prueba es fuera de IBD");
        let id = ids::block_id(&blocks[2].header);
        // Un compacto al que le falta la coinbase (como si no estuviera en la mempool).
        let a_medias = || {
            let mut cb = crate::compact::build(&blocks[2], 7);
            let key = quantic_p2p::compact::ShortIdKey::new(&blocks[2].header, 7);
            cb.prefilled.clear();
            cb.short_ids
                .insert(0, key.short_id(&ids::wtxid(&blocks[2].txs[0])));
            cb
        };
        let (quien, _) = pedidos[0];
        let acts = s.on_cmpct(&mut c, &Mempool::default(), quien, a_medias(), ahora);
        assert!(
            matches!(&acts[..], [Action::Send(_, Message::GetBlockTxn(_))]),
            "{acts:?}"
        );
        // No lo tiene (o no lo puede leer): el compacto a medias se olvida y el bloque se pide
        // de nuevo.
        let acts = s.on_message(
            &mut c,
            quien,
            Message::NotFound(vec![(InvKind::Block, id)]),
            ahora,
            t,
        );
        assert!(s.partials.is_empty());
        let otra = getdata(&acts);
        assert_eq!(otra.len(), 1, "{acts:?}");
        // El compacto del par al que se le pidió ahora no se ignora.
        let (nuevo, _) = otra[0];
        let acts = s.on_cmpct(&mut c, &Mempool::default(), nuevo, a_medias(), ahora);
        assert!(
            matches!(&acts[..], [Action::Send(x, Message::GetBlockTxn(g))] if *x == nuevo && g.block == id),
            "{acts:?}"
        );
    }

    #[test]
    fn compacto_no_pedido_se_ignora_sin_castigo() {
        let (_src, blocks) = source(3);
        let mut c = chain();
        let t = Instant::now();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&c, addr(1), &info(), NOW, t);
        let cb = crate::compact::build(&blocks[0], 1);
        let mp = Mempool::default();
        let acts = s.on_cmpct(&mut c, &mp, addr(1), cb, NOW);
        assert!(
            acts.iter()
                .all(|a| !matches!(a, Action::Punish(..) | Action::Disconnect(..)))
        );
        assert_eq!(c.tip().map(|t| t.height), Some(0), "no se aceptó");
    }

    #[test]
    fn sirve_como_mucho_16_bloques_por_getdata() {
        let (mut src, blocks) = source(20);
        let t = Instant::now();
        let mut s = Sync::new(SyncConfig::default());
        s.on_ready(&src, addr(1), &info(), NOW, t);
        let items = blocks
            .iter()
            .map(|b| (InvKind::Block, ids::block_id(&b.header)))
            .collect();
        let acts = s.on_message(&mut src, addr(1), Message::GetData(items), NOW, t);
        let served = acts
            .iter()
            .filter(|a| matches!(a, Action::Send(_, Message::Block(_))))
            .count();
        assert_eq!(served, 16);
        assert!(
            acts.iter()
                .any(|a| matches!(a, Action::Send(_, Message::NotFound(v)) if v.len() == 4))
        );
        // Y getheaders desde el génesis devuelve los 20.
        let g = src.hash_at(0).unwrap();
        let acts = s.on_message(&mut src, addr(1), Message::GetHeaders(vec![g]), NOW, t);
        assert!(
            acts.iter()
                .any(|a| matches!(a, Action::Send(_, Message::Headers(v)) if v.len() == 20))
        );
    }

    /// Dos de tres bloques ya en la cadena y los pares listos con los encabezados de los tres:
    /// el tercero queda pedido a uno de ellos.
    fn falta_uno(pares: &[SocketAddr]) -> (Chain, Vec<Block>, Sync, Instant, SocketAddr) {
        let (_, blocks) = source(3);
        let mut c = chain();
        for b in &blocks[..2] {
            c.process_block(b, NOW).unwrap();
        }
        let mut s = Sync::new(SyncConfig::default());
        let t = Instant::now();
        let ahora = T0 + 10;
        let mut pedidos = Vec::new();
        for &a in pares {
            s.on_ready(&c, a, &info(), ahora, t);
            pedidos.extend(getdata(&s.on_message(
                &mut c,
                a,
                headers(&blocks),
                ahora,
                t,
            )));
        }
        assert_eq!(pedidos.len(), 1, "{pedidos:?}");
        (c, blocks, s, t, pedidos[0].0)
    }

    fn sin_castigo(acts: &[Action]) {
        assert!(
            acts.iter()
                .all(|a| !matches!(a, Action::Punish(..) | Action::Disconnect(..))),
            "{acts:?}"
        );
    }

    #[test]
    fn notfound_lo_pide_enseguida_a_otro_par_y_no_al_mismo() {
        let (mut c, blocks, mut s, t, quien) = falta_uno(&[addr(1), addr(2)]);
        let id = ids::block_id(&blocks[2].header);
        let acts = s.on_message(
            &mut c,
            quien,
            Message::NotFound(vec![(InvKind::Block, id)]),
            T0 + 10,
            t,
        );
        sin_castigo(&acts);
        let otra = getdata(&acts);
        assert_eq!(otra.len(), 1, "{acts:?}");
        let (otro, ref pedido) = otra[0];
        assert_ne!(otro, quien, "no se le vuelve a pedir al que no lo tiene");
        assert_eq!(pedido, &vec![id]);
        // Llega del otro par, sin esperar.
        s.on_message(
            &mut c,
            otro,
            Message::Block(Box::new(blocks[2].clone())),
            T0 + 10,
            t,
        );
        assert_eq!(c.tip().map(|e| e.height), Some(3));
        // Y lo anotado del primero ya no hace falta.
        s.tick(&c, t);
        assert!(s.peers[&quien].notfound.is_empty());
    }

    #[test]
    fn con_un_solo_par_notfound_se_reintenta_despues_con_espera_creciente() {
        let (mut c, blocks, mut s, t, a) = falta_uno(&[addr(1)]);
        let id = ids::block_id(&blocks[2].header);
        let nf = || Message::NotFound(vec![(InvKind::Block, id)]);
        // Primer notfound: no se vuelve a pedir enseguida ni antes de 2 s.
        let acts = s.on_message(&mut c, a, nf(), T0 + 10, t);
        sin_castigo(&acts);
        assert!(getdata(&acts).is_empty(), "{acts:?}");
        let acts = s.tick(&c, t + Duration::from_millis(1_999));
        sin_castigo(&acts);
        assert!(getdata(&acts).is_empty(), "{acts:?}");
        // A los 2 s, sí.
        let t1 = t + NOTFOUND_RETRY_MIN;
        let acts = s.tick(&c, t1);
        assert_eq!(getdata(&acts), vec![(a, vec![id])]);
        // Segundo notfound: ahora espera el doble.
        let acts = s.on_message(&mut c, a, nf(), T0 + 10, t1);
        assert!(getdata(&acts).is_empty(), "{acts:?}");
        assert!(getdata(&s.tick(&c, t1 + Duration::from_millis(3_999))).is_empty());
        let t2 = t1 + 2 * NOTFOUND_RETRY_MIN;
        assert_eq!(getdata(&s.tick(&c, t2)), vec![(a, vec![id])]);
        // Si al final lo tiene, se acepta.
        s.on_message(
            &mut c,
            a,
            Message::Block(Box::new(blocks[2].clone())),
            T0 + 10,
            t2,
        );
        assert_eq!(c.tip().map(|e| e.height), Some(3));
    }

    #[test]
    fn un_par_que_siempre_responde_notfound_no_provoca_un_bucle() {
        let (mut c, blocks, mut s, t, a) = falta_uno(&[addr(1)]);
        let id = ids::block_id(&blocks[2].header);
        let mut ahora = t;
        let mut pedidos = 1;
        let mut esperas = Vec::new();
        // Un minuto de cada vez durante media hora: cada respuesta dobla la espera, hasta el
        // tope; nunca se pide otra vez en la misma vuelta del notfound.
        let mut desde = ahora;
        for _ in 0..30 * 60 {
            let acts = s.on_message(
                &mut c,
                a,
                Message::NotFound(vec![(InvKind::Block, id)]),
                T0 + 10,
                ahora,
            );
            sin_castigo(&acts);
            assert!(getdata(&acts).is_empty(), "{acts:?}");
            // Se avanza de a 1 s hasta que se vuelve a pedir.
            loop {
                ahora += Duration::from_secs(1);
                let acts = s.tick(&c, ahora);
                sin_castigo(&acts);
                if !getdata(&acts).is_empty() {
                    break;
                }
                assert!(ahora.duration_since(desde) <= NOTFOUND_RETRY_MAX);
            }
            esperas.push(ahora.duration_since(desde).as_secs());
            desde = ahora;
            pedidos += 1;
            if ahora.duration_since(t) > Duration::from_secs(30 * 60) {
                break;
            }
        }
        assert_eq!(&esperas[..6], &[2, 4, 8, 16, 32, 60], "{esperas:?}");
        assert!(esperas[6..].iter().all(|&e| e == 60), "{esperas:?}");
        // En media hora, unos 35 pedidos y no miles.
        assert!(pedidos < 40, "{pedidos}");
        assert_eq!(c.tip().map(|e| e.height), Some(2));
    }

    #[test]
    fn con_el_registro_de_notfound_lleno_no_se_piden_bloques_nuevos_a_ese_par() {
        // Ventana de 4: tras 4 notfound vigentes, al par no se le pide nada más, y ninguna de
        // las 4 entradas se olvida mientras su plazo siga vigente.
        let (_, blocks) = source(8);
        let mut c = chain();
        let cfg = SyncConfig {
            window: 4,
            ..SyncConfig::default()
        };
        let mut s = Sync::new(cfg);
        let t = Instant::now();
        let a = addr(1);
        s.on_ready(&c, a, &info(), NOW, t);
        let acts = s.on_message(&mut c, a, headers(&blocks), NOW, t);
        let pedidos: Vec<Hash48> = getdata(&acts).into_iter().flat_map(|(_, v)| v).collect();
        assert_eq!(pedidos.len(), 4, "{acts:?}");
        let nf = pedidos.iter().map(|id| (InvKind::Block, *id)).collect();
        let acts = s.on_message(&mut c, a, Message::NotFound(nf), NOW, t);
        assert!(getdata(&acts).is_empty(), "{acts:?}");
        assert_eq!(s.peers[&a].notfound.len(), 4);
        let casi = t + NOTFOUND_RETRY_MIN - Duration::from_millis(1);
        assert!(getdata(&s.tick(&c, casi)).is_empty());
        assert!(
            pedidos
                .iter()
                .all(|id| s.peers[&a].notfound.contains_key(id))
        );
        // Al vencer el plazo se le vuelven a pedir esos mismos, no otros.
        let mas: Vec<Hash48> = getdata(&s.tick(&c, t + NOTFOUND_RETRY_MIN))
            .into_iter()
            .flat_map(|(_, v)| v)
            .collect();
        assert_eq!(mas.len(), 4);
        assert!(mas.iter().all(|id| pedidos.contains(id)));
    }

    #[test]
    fn con_mas_bloques_que_la_ventana_y_el_reloj_parado_cada_bloque_se_pide_una_vez() {
        // Un solo par, que responde notfound a todo, y más bloques que la ventana (1024): con el
        // reloj parado ninguna espera vence, así que ningún bloque se debe pedir dos veces.
        let (_, blocks) = source(1_100);
        let mut c = chain();
        let mut s = Sync::new(SyncConfig::default());
        let t = Instant::now();
        let a = addr(1);
        s.on_ready(&c, a, &info(), NOW, t);
        let mut acts = s.on_message(&mut c, a, headers(&blocks), NOW, t);
        let mut veces: HashMap<Hash48, u32> = HashMap::new();
        let mut vueltas = 0;
        loop {
            sin_castigo(&acts);
            let pedidos: Vec<Hash48> = getdata(&acts).into_iter().flat_map(|(_, v)| v).collect();
            if pedidos.is_empty() {
                acts = s.tick(&c, t);
                if getdata(&acts).is_empty() {
                    break;
                }
                continue;
            }
            for id in &pedidos {
                *veces.entry(*id).or_default() += 1;
            }
            vueltas += 1;
            assert!(
                vueltas < 1_000,
                "no termina: {} pedidos",
                veces.values().sum::<u32>()
            );
            let nf = pedidos.into_iter().map(|id| (InvKind::Block, id)).collect();
            acts = s.on_message(&mut c, a, Message::NotFound(nf), NOW, t);
        }
        let repetidos = veces.values().filter(|&&n| n > 1).count();
        assert_eq!(repetidos, 0, "{repetidos} bloques pedidos más de una vez");
        assert_eq!(veces.len(), 1_024, "toda la ventana, una vez");
        // Lo anotado no pasa de la ventana.
        assert!(s.peers[&a].notfound.len() <= 1_024);
    }
}
