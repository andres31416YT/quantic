//! Gestor de conexiones (tarea M0-5).
//!
//! * **10 salientes de retransmisión completa** (configurable hacia arriba, nunca por debajo de
//!   [`MIN_OUTBOUND`]) y **2 salientes solo-bloques**, que no retransmiten transacciones ni
//!   direcciones: dificultan que un atacante descubra la topología. Total 12.
//! * **Anclas**: al apagar se guardan las salientes solo-bloques en `anchors.dat`; al arrancar se
//!   prueban primero y el archivo se borra.
//! * **Conexiones de prueba** (*feelers*): cada 2 min, una conexión corta a una dirección de
//!   *new* para pasarla a *tried* si responde. También prueban la dirección vieja de una colisión
//!   de *tried* (*test-before-evict*).
//! * Máximo 2 salientes por grupo de red (salvo regtest, `allow_same_netgroup`).
//! * Una dirección que falló no se reintenta antes de 10 min; la espera se duplica con cada
//!   fallo (hasta 64×).
//! * **Entrantes**: máximo 117 y 4 por IP. Al llenarse se desaloja como Bitcoin Core: se protege
//!   a los pares de menor latencia, a los que nos dieron bloques o transacciones hace poco, a los
//!   más antiguos y a una muestra de grupos de red distintos; se desaloja al más nuevo del grupo
//!   de red más representado.
//! * **Rotación anti-eclipse**: si en 30 min la punta no avanza y algún par anunció más altura,
//!   se abre una saliente extra temporal.
//!
//! El gestor se pone entre las conexiones y el nodo: atiende `addr` y `getaddr`, y reenvía al
//! nodo el resto de los eventos.
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_primitives::DecodeError;
use serde::Serialize;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Notify, mpsc},
};
use tracing::{debug, info, warn};

use crate::{
    MAX_ADDR, MAX_INBOUND, MIN_OUTBOUND,
    addrman::{AddrMan, AddrRateLimiter, ip_group, net_group, rand_u64},
    banman::{BanMan, canonical_ip},
    bootstrap::{SeedResolver, accept_answers, seed_source},
    inbound::{self, InboundPolicy},
    limiter::{HandshakeLimiter, MAX_CONCURRENT_HANDSHAKES},
    message::{AddrEntry, Message},
    peer::{Link, NODE_NETWORK, PeerContext, PeerEvent, PeerInfo, PeerStats, run_peer, unix_now},
    store,
};

/// Salientes solo-bloques.
pub const BLOCK_RELAY_OUTBOUND: usize = 2;
/// Entrantes por IP.
pub const MAX_INBOUND_PER_IP: usize = 4;
/// Salientes por grupo de red.
pub const MAX_OUTBOUND_PER_GROUP: usize = 2;
const ANCHORS_MAGIC: [u8; 4] = *b"QANC";
const ANCHORS_VERSION: u8 = 1;

/// Tipo de conexión.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnType {
    /// La abrió el par.
    Inbound,
    /// Saliente de retransmisión completa.
    OutboundFull,
    /// Saliente solo-bloques.
    BlockRelay,
    /// Manual (`addnode` o `connect`): no cuenta en el límite de salientes.
    Manual,
    /// Conexión de prueba corta.
    Feeler,
}

impl ConnType {
    fn outbound(self) -> bool {
        self != ConnType::Inbound
    }
    /// ¿Intercambia direcciones y transacciones?
    pub fn relays(self) -> bool {
        matches!(
            self,
            ConnType::Inbound | ConnType::OutboundFull | ConnType::Manual
        )
    }
}

/// Plazos del gestor (configurables para las pruebas).
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Cada cuánto se revisan las conexiones.
    pub tick: Duration,
    /// Cada cuánto se hace una conexión de prueba.
    pub feeler_interval: Duration,
    /// Cada cuánto se guarda `peers.dat`.
    pub dump_interval: Duration,
    /// Espera mínima antes de reintentar una dirección que falló.
    pub retry_base: Duration,
    /// Punta sin avanzar este tiempo: saliente extra.
    pub stale_tip: Duration,
    /// Plazo para abrir el socket TCP.
    pub connect_timeout: Duration,
    /// Espera máxima entre reintentos de un enlace manual (`connect` / `addnode`).
    pub manual_retry: Duration,
    /// Espera mínima entre reintentos de un enlace manual. Se duplica en cada intento hasta
    /// `manual_retry` y solo vuelve al mínimo cuando un enlace listo duró al menos `manual_retry`.
    pub manual_retry_min: Duration,
    /// Sin salientes a este tiempo del arranque: se consultan las semillas DNS.
    pub dns_delay: Duration,
    /// Sin salientes a este tiempo del arranque: se usa la lista fija.
    pub fixed_delay: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(1),
            feeler_interval: Duration::from_secs(2 * 60),
            dump_interval: Duration::from_secs(15 * 60),
            retry_base: Duration::from_secs(10 * 60),
            stale_tip: Duration::from_secs(30 * 60),
            connect_timeout: Duration::from_secs(5),
            manual_retry: Duration::from_secs(60),
            manual_retry_min: Duration::from_secs(5),
            dns_delay: Duration::from_secs(11),
            fixed_delay: Duration::from_secs(60),
        }
    }
}

/// Configuración.
#[derive(Clone)]
pub struct ConnManConfig {
    /// Salientes de retransmisión completa (se fuerza ≥ [`MIN_OUTBOUND`]).
    pub outbound_full: usize,
    /// Salientes solo-bloques.
    pub block_relay: usize,
    /// Entrantes máximas.
    pub max_inbound: usize,
    /// Entrantes por IP.
    pub max_inbound_per_ip: usize,
    /// Solo conectar a estas (pruebas). Desactiva libreta, semillas y conexiones de prueba.
    pub connect: Vec<SocketAddr>,
    /// Conexiones manuales permanentes, fuera del límite de salientes.
    pub addnode: Vec<SocketAddr>,
    /// Direcciones semilla (se cargan en la libreta si está vacía).
    pub seeds: Vec<SocketAddr>,
    /// Carpeta de datos (`peers.dat`, `anchors.dat`). `None`: nada en disco.
    pub datadir: Option<PathBuf>,
    /// Dirección con la que nos anunciamos (si escuchamos en una dirección concreta).
    pub advertise: Option<SocketAddr>,
    /// Plazos.
    pub timing: Timing,
    /// Semillas DNS (por defecto, las de `ChainParams`).
    pub dns_seeds: Vec<String>,
    /// Lista fija de respaldo (por defecto, la de `ChainParams`).
    pub fixed_seeds: Vec<SocketAddr>,
    /// ¿Usar las semillas DNS?
    pub dnsseed: bool,
    /// ¿Usar la lista fija?
    pub fixedseeds: bool,
    /// Resolvedor DNS (con validación DNSSEC). Sin él no se consultan semillas DNS.
    pub resolver: Option<Arc<dyn SeedResolver>>,
    /// ¿Exigir DNSSEC en las respuestas? Siempre `true` en un nodo real.
    pub require_dnssec: bool,
    /// Puerto que se usa con las IP que dan las semillas DNS (0 = el de la red).
    pub seed_port: u16,
}

impl std::fmt::Debug for ConnManConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnManConfig")
            .field("outbound_full", &self.outbound_full)
            .field("connect", &self.connect)
            .field("addnode", &self.addnode)
            .field("dns_seeds", &self.dns_seeds)
            .field("fixed_seeds", &self.fixed_seeds)
            .field("resolver", &self.resolver.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for ConnManConfig {
    fn default() -> Self {
        Self {
            outbound_full: MIN_OUTBOUND,
            block_relay: BLOCK_RELAY_OUTBOUND,
            max_inbound: MAX_INBOUND,
            max_inbound_per_ip: MAX_INBOUND_PER_IP,
            connect: Vec::new(),
            addnode: Vec::new(),
            seeds: Vec::new(),
            datadir: None,
            advertise: None,
            timing: Timing::default(),
            dns_seeds: Vec::new(),
            fixed_seeds: Vec::new(),
            dnsseed: true,
            fixedseeds: true,
            resolver: None,
            require_dnssec: true,
            seed_port: 0,
        }
    }
}

/// Fila de `getpeerinfo`.
#[derive(Clone, Debug, Serialize)]
pub struct PeerSnapshot {
    /// Dirección.
    pub addr: String,
    /// ¿Entrante?
    pub inbound: bool,
    /// Tipo.
    pub connection_type: ConnType,
    /// ¿Terminó el apretón de manos?
    pub ready: bool,
    /// Versión del protocolo.
    pub version: Option<u32>,
    /// Altura que anunció al conectar.
    pub start_height: Option<u64>,
    /// Servicios que anunció (1 = completo; 1024 = podado, solo los últimos 1.440 bloques).
    pub services: Option<u64>,
    /// Puntaje de mal comportamiento.
    pub misbehavior: u32,
    /// Bytes enviados.
    pub bytes_sent: u64,
    /// Bytes recibidos.
    pub bytes_recv: u64,
    /// Latencia del último ping, ms.
    pub ping_ms: Option<u64>,
    /// Segundos conectado.
    pub conn_secs: u64,
}

struct PeerEntry {
    conn: ConnType,
    connected_at: u64,
    started: Instant,
    ready: bool,
    /// Hora (unix, s) en que quedó lista; 0 si todavía no.
    ready_at: u64,
    evicting: bool,
    info: Option<PeerInfo>,
    sender: Option<mpsc::Sender<Message>>,
    stats: Option<Arc<PeerStats>>,
    close: Arc<Notify>,
    last_block: u64,
    last_tx: u64,
    getaddr_answered: bool,
    addr_limiter: AddrRateLimiter,
}

/// Datos de un candidato a desalojo.
#[derive(Clone, Debug)]
pub struct EvictionCandidate {
    /// Dirección.
    pub addr: SocketAddr,
    /// Segundos Unix en que se conectó.
    pub connected_at: u64,
    /// Latencia mínima conocida (ms; `u64::MAX` si no hay).
    pub min_ping_ms: u64,
    /// Última vez que nos dio un bloque.
    pub last_block: u64,
    /// Última vez que nos dio una transacción.
    pub last_tx: u64,
    /// Hash con llave del grupo de red (para proteger grupos al azar pero de forma estable).
    pub keyed_group: u64,
}

fn protect_by<F: Fn(&EvictionCandidate) -> u64>(
    v: &mut Vec<EvictionCandidate>,
    n: usize,
    key: F,
    keep_highest: bool,
) {
    v.sort_by_key(|c| key(c));
    if keep_highest {
        let k = v.len().saturating_sub(n);
        v.truncate(k);
    } else {
        let k = n.min(v.len());
        v.drain(..k);
    }
}

/// Elige a quién desalojar entre las entrantes (algoritmo de Bitcoin Core). `None`: todas
/// están protegidas y la nueva conexión se rechaza.
pub fn select_eviction(mut v: Vec<EvictionCandidate>) -> Option<SocketAddr> {
    // 4 grupos de red al azar (estable por la llave).
    protect_by(&mut v, 4, |c| c.keyed_group, true);
    // 8 de menor latencia.
    protect_by(&mut v, 8, |c| c.min_ping_ms, false);
    // 4 que dieron transacciones hace poco, 4 que dieron bloques hace poco.
    protect_by(&mut v, 4, |c| c.last_tx, true);
    protect_by(&mut v, 4, |c| c.last_block, true);
    // La mitad de las restantes, las más antiguas.
    let half = v.len() / 2;
    protect_by(&mut v, half, |c| u64::MAX - c.connected_at, true);
    if v.is_empty() {
        return None;
    }
    // Grupo de red más representado; empate: el que tiene la conexión más nueva.
    let mut groups: HashMap<Vec<u8>, Vec<&EvictionCandidate>> = HashMap::new();
    for c in &v {
        groups.entry(net_group(&c.addr)).or_default().push(c);
    }
    let biggest = groups
        .values()
        .max_by_key(|g| (g.len(), g.iter().map(|c| c.connected_at).max().unwrap_or(0)))?;
    biggest
        .iter()
        .max_by_key(|c| c.connected_at)
        .map(|c| c.addr)
}

/// Reintento de un enlace manual (`connect` / `addnode`): espera exponencial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ManualRetry {
    /// Antes de esta hora (unix, s) no se vuelve a intentar.
    next: u64,
    /// Espera que se aplicará después del próximo intento, s.
    wait: u64,
}

impl ManualRetry {
    /// Límites en segundos `(mínimo, máximo)`, con el mínimo nunca por encima del máximo ni en 0.
    fn bounds(t: &Timing) -> (u64, u64) {
        let max = t.manual_retry.as_secs().max(1);
        (t.manual_retry_min.as_secs().clamp(1, max), max)
    }
    /// ¿Toca intentar? Sin intentos previos, sí.
    fn due(prev: Option<&Self>, now: u64) -> bool {
        prev.is_none_or(|r| now >= r.next)
    }
    /// Estado tras un intento en `now`: espera la actual y duplica la siguiente, con tope.
    fn after_attempt(prev: Option<Self>, now: u64, (min, max): (u64, u64)) -> Self {
        let wait = prev.map_or(min, |r| r.wait).clamp(min, max);
        Self {
            next: now.saturating_add(wait),
            wait: wait.saturating_mul(2).min(max),
        }
    }
    /// Estado tras cerrarse un enlace que estuvo listo `lived` segundos. Solo un enlace que
    /// aguantó al menos el máximo vuelve al mínimo: un par que acepta y corta enseguida no
    /// consigue que lo reintentemos más seguido.
    fn after_close(
        prev: Option<Self>,
        lived: u64,
        now: u64,
        (min, max): (u64, u64),
    ) -> Option<Self> {
        if lived >= max {
            Some(Self {
                next: now.saturating_add(min),
                wait: min.saturating_mul(2).min(max),
            })
        } else {
            prev
        }
    }
}

struct State {
    addrman: AddrMan,
    peers: HashMap<SocketAddr, PeerEntry>,
    addnode: Vec<SocketAddr>,
    onetry: Vec<SocketAddr>,
    manual_tries: HashMap<SocketAddr, ManualRetry>,
    anchors: Vec<SocketAddr>,
    last_feeler: u64,
    last_dump: u64,
    tip_height: u64,
    tip_changed_at: u64,
    extra_outbound: bool,
    group_key: u64,
    started: Instant,
    dns_done: bool,
    fixed_done: bool,
}

/// Política para elegir la siguiente saliente (separada para probarla sin red).
#[derive(Clone, Copy, Debug)]
pub struct OutboundPolicy {
    /// ¿Se permiten varias por grupo? (solo regtest)
    pub allow_same_netgroup: bool,
    /// Espera mínima tras un fallo, segundos.
    pub retry_base_secs: u64,
}

/// Elige la siguiente dirección para una saliente, respetando el máximo por grupo de red,
/// los baneos y la espera tras fallos. `connected` son las salientes vigentes.
pub fn next_outbound(
    addrman: &AddrMan,
    connected: &[SocketAddr],
    banman: &BanMan,
    skip: &HashSet<SocketAddr>,
    policy: OutboundPolicy,
    now: u64,
) -> Option<SocketAddr> {
    let mut per_group: HashMap<Vec<u8>, usize> = HashMap::new();
    for c in connected {
        *per_group.entry(net_group(c)).or_default() += 1;
    }
    addrman.select_where(false, now, |i| {
        let a = i.addr;
        if connected.contains(&a) || skip.contains(&a) || banman.is_banned(a.ip(), now) {
            return false;
        }
        if !policy.allow_same_netgroup
            && per_group.get(&net_group(&a)).copied().unwrap_or(0) >= MAX_OUTBOUND_PER_GROUP
        {
            return false;
        }
        // Tras un fallo: 10 min, y el doble con cada fallo siguiente (hasta 64×).
        if i.attempts > 0 {
            let wait = policy.retry_base_secs << (i.attempts - 1).min(6);
            if now.saturating_sub(i.last_try) < wait {
                return false;
            }
        }
        true
    })
}

/// Gestor de conexiones.
pub struct ConnMan {
    cfg: ConnManConfig,
    ctx_full: Arc<PeerContext>,
    ctx_block: Arc<PeerContext>,
    banman: Arc<BanMan>,
    state: Mutex<State>,
    internal: mpsc::Sender<PeerEvent>,
    to_node: mpsc::Sender<PeerEvent>,
    allow_same_netgroup: bool,
    local: HashSet<SocketAddr>,
}

fn anchors_path(cfg: &ConnManConfig) -> Option<PathBuf> {
    cfg.datadir.as_ref().map(|d| d.join("anchors.dat"))
}

fn peers_path(cfg: &ConnManConfig) -> Option<PathBuf> {
    cfg.datadir.as_ref().map(|d| d.join("peers.dat"))
}

fn encode_anchors(v: &[SocketAddr]) -> Vec<u8> {
    let list: Vec<AddrEntry> = v
        .iter()
        .take(BLOCK_RELAY_OUTBOUND)
        .map(|a| AddrEntry {
            time: 0,
            services: NODE_NETWORK,
            addr: *a,
        })
        .collect();
    let m = Message::Addr(list).encode();
    store::seal(
        ANCHORS_MAGIC,
        ANCHORS_VERSION,
        m.get(1..).unwrap_or_default(),
    )
}

fn decode_anchors(b: &[u8]) -> Result<Vec<SocketAddr>, DecodeError> {
    let payload =
        store::open(ANCHORS_MAGIC, ANCHORS_VERSION, b).ok_or(DecodeError::Invalid("anchors"))?;
    let mut framed = vec![crate::message::TAG_ADDR];
    framed.extend_from_slice(payload);
    match Message::decode(&framed)? {
        Message::Addr(v) => Ok(v
            .into_iter()
            .take(BLOCK_RELAY_OUTBOUND)
            .map(|e| e.addr)
            .collect()),
        _ => Err(DecodeError::Invalid("anchors")),
    }
}

impl ConnMan {
    /// Arranca el gestor. Los eventos que no atiende llegan a `to_node`.
    pub fn start(
        ctx: PeerContext,
        mut cfg: ConnManConfig,
        to_node: mpsc::Sender<PeerEvent>,
    ) -> Arc<Self> {
        cfg.outbound_full = cfg.outbound_full.max(MIN_OUTBOUND);
        if cfg.seed_port == 0 {
            cfg.seed_port = ctx.params.default_port;
        }
        let allow = ctx.params.allow_same_netgroup;
        if allow {
            // Regtest: todos los nodos de prueba comparten 127.0.0.1.
            cfg.max_inbound_per_ip = usize::MAX;
        }
        let now = unix_now();
        let addrman = match peers_path(&cfg) {
            Some(p) => AddrMan::load(&p, allow, now),
            None => AddrMan::new(allow),
        };
        let anchors = anchors_path(&cfg)
            .and_then(|p| {
                let raw = store::read_limited(&p);
                // Se borra siempre: un ancla que no sirvió no se reintenta en el próximo arranque.
                let _ = std::fs::remove_file(&p);
                raw
            })
            .and_then(|b| decode_anchors(&b).ok())
            .unwrap_or_default();
        if !anchors.is_empty() {
            info!(?anchors, "anclas cargadas");
        }
        let banman = ctx.banman.clone();
        let mut ctx_block = ctx.clone();
        ctx_block.relay = false;
        let (internal, rx) = mpsc::channel(4096);
        let local: HashSet<SocketAddr> = cfg.advertise.into_iter().collect();
        let cm = Arc::new(Self {
            state: Mutex::new(State {
                addrman,
                peers: HashMap::new(),
                addnode: cfg.addnode.clone(),
                onetry: Vec::new(),
                manual_tries: HashMap::new(),
                anchors,
                last_feeler: now,
                last_dump: now,
                tip_height: ctx.height.load(Ordering::Relaxed),
                tip_changed_at: now,
                extra_outbound: false,
                group_key: rand_u64(),
                started: Instant::now(),
                dns_done: false,
                fixed_done: false,
            }),
            ctx_full: Arc::new(ctx),
            ctx_block: Arc::new(ctx_block),
            banman,
            internal,
            to_node,
            allow_same_netgroup: allow,
            local,
            cfg,
        });
        tokio::spawn(cm.clone().run(rx));
        cm
    }

    /// Escucha entrantes en `listener`.
    pub fn listen(self: &Arc<Self>, listener: TcpListener) {
        let limiter = if self.allow_same_netgroup {
            HandshakeLimiter::new(MAX_CONCURRENT_HANDSHAKES, u32::MAX)
        } else {
            HandshakeLimiter::default()
        };
        tokio::spawn(inbound::serve(
            listener,
            self.ctx_full.clone(),
            limiter,
            self.clone(),
            self.internal.clone(),
        ));
    }

    async fn run(self: Arc<Self>, mut rx: mpsc::Receiver<PeerEvent>) {
        let mut tick = tokio::time::interval(self.cfg.timing.tick);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                ev = rx.recv() => {
                    let Some(ev) = ev else { return };
                    if let Some(fwd) = self.on_event(ev)
                        && self.to_node.send(fwd).await.is_err()
                    {
                        return;
                    }
                }
                _ = tick.tick() => self.maintain(),
            }
        }
    }

    /// Atiende un evento de una conexión. Devuelve lo que hay que reenviar al nodo.
    fn on_event(&self, ev: PeerEvent) -> Option<PeerEvent> {
        let now = unix_now();
        let mut st = self.state.lock();
        match ev {
            PeerEvent::Ready {
                addr,
                outbound,
                info,
                tx_relay,
                sender,
                stats,
            } => {
                let e = st.peers.get_mut(&addr)?;
                e.ready = true;
                e.ready_at = now;
                e.info = Some(info.clone());
                e.sender = Some(sender.clone());
                e.stats = Some(stats.clone());
                let conn = e.conn;
                match conn {
                    ConnType::Feeler => {
                        e.close.notify_one();
                        st.addrman.good(&addr, now);
                        debug!(%addr, "conexión de prueba exitosa");
                        return None;
                    }
                    ConnType::Inbound => {
                        // Su dirección de escucha: la IP desde la que llegó y el puerto que anunció.
                        let port = info.addr_from.port();
                        if port != 0 {
                            let a = SocketAddr::new(addr.ip(), port);
                            st.addrman.add(
                                &[AddrEntry {
                                    time: now,
                                    services: info.services,
                                    addr: a,
                                }],
                                addr.ip(),
                                now,
                            );
                        }
                    }
                    ConnType::OutboundFull | ConnType::Manual => {
                        st.addrman.good(&addr, now);
                        let _ = sender.try_send(Message::GetAddr);
                        if let Some(e) = st.peers.get_mut(&addr) {
                            e.addr_limiter.on_getaddr_sent();
                        }
                        if let Some(me) = self.cfg.advertise {
                            let _ = sender.try_send(Message::Addr(vec![AddrEntry {
                                time: now,
                                services: NODE_NETWORK,
                                addr: me,
                            }]));
                        }
                    }
                    ConnType::BlockRelay => st.addrman.good(&addr, now),
                }
                info!(%addr, ?conn, height = info.start_height, "par listo");
                Some(PeerEvent::Ready {
                    addr,
                    outbound,
                    tx_relay: tx_relay && conn.relays(),
                    info,
                    sender,
                    stats,
                })
            }
            PeerEvent::Message(addr, msg) => {
                let conn = st.peers.get(&addr).map(|e| e.conn)?;
                match msg {
                    Message::Addr(list) => {
                        if !conn.relays() {
                            return None;
                        }
                        let n = st
                            .peers
                            .get_mut(&addr)
                            .map_or(0, |e| e.addr_limiter.take(list.len(), now_f()));
                        let accepted = list.get(..n).unwrap_or_default().to_vec();
                        st.addrman.add(&accepted, addr.ip(), now);
                        // Retransmitir anuncios frescos y chicos a dos pares (como Bitcoin Core).
                        if list.len() <= 10 {
                            let fresh: Vec<AddrEntry> = accepted
                                .into_iter()
                                .filter(|e| now.saturating_sub(e.time) < 10 * 60)
                                .collect();
                            if !fresh.is_empty() {
                                relay_addr(&st, addr, &fresh);
                            }
                        }
                        None
                    }
                    Message::GetAddr => {
                        // Solo a entrantes y una vez por conexión: evita el rastreo de la libreta.
                        let list = st.addrman.get_addr(MAX_ADDR, now);
                        if let Some(e) = st.peers.get_mut(&addr)
                            && conn == ConnType::Inbound
                            && !e.getaddr_answered
                        {
                            e.getaddr_answered = true;
                            if let Some(s) = &e.sender {
                                let _ = s.try_send(Message::Addr(list));
                            }
                        }
                        None
                    }
                    m => {
                        if let Some(e) = st.peers.get_mut(&addr) {
                            match &m {
                                Message::Block(_)
                                | Message::CmpctBlock(_)
                                | Message::BlockTxn(_)
                                | Message::Headers(_) => e.last_block = now,
                                Message::Tx(_) => e.last_tx = now,
                                _ => {}
                            }
                        }
                        Some(PeerEvent::Message(addr, m))
                    }
                }
            }
            PeerEvent::Disconnected(addr, why) => {
                let e = st.peers.remove(&addr)?;
                if e.conn.outbound() && !e.ready {
                    st.addrman.attempt(&addr, true, now);
                }
                if e.conn == ConnType::Manual && e.ready {
                    let lived = now.saturating_sub(e.ready_at);
                    let bounds = ManualRetry::bounds(&self.cfg.timing);
                    let prev = st.manual_tries.get(&addr).copied();
                    if let Some(r) = ManualRetry::after_close(prev, lived, now, bounds) {
                        st.manual_tries.insert(addr, r);
                    }
                }
                debug!(%addr, conn = ?e.conn, %why, "conexión cerrada");
                (e.ready && e.conn != ConnType::Feeler)
                    .then_some(PeerEvent::Disconnected(addr, why))
            }
        }
    }

    fn open(&self, st: &mut State, addr: SocketAddr, conn: ConnType, now: u64) {
        let close = Arc::new(Notify::new());
        st.peers.insert(
            addr,
            PeerEntry {
                conn,
                connected_at: now,
                started: Instant::now(),
                ready: false,
                ready_at: 0,
                evicting: false,
                info: None,
                sender: None,
                stats: None,
                close: close.clone(),
                last_block: 0,
                last_tx: 0,
                getaddr_answered: false,
                addr_limiter: AddrRateLimiter::new(now_f()),
            },
        );
        st.addrman.attempt(&addr, false, now);
        let ctx = if conn == ConnType::BlockRelay {
            self.ctx_block.clone()
        } else {
            self.ctx_full.clone()
        };
        let events = self.internal.clone();
        let timeout = self.cfg.timing.connect_timeout;
        debug!(%addr, ?conn, "abriendo saliente");
        tokio::spawn(async move {
            match tokio::time::timeout(timeout, TcpStream::connect(addr)).await {
                Ok(Ok(s)) => {
                    crate::peer::sin_nagle(&s, addr);
                    let link = Link {
                        addr,
                        outbound: true,
                        permit: None,
                        close,
                    };
                    run_peer(s, link, ctx, events).await;
                }
                _ => {
                    let _ = events
                        .send(PeerEvent::Disconnected(addr, "no se pudo conectar".into()))
                        .await;
                }
            }
        });
    }

    fn count(st: &State, conn: ConnType) -> usize {
        st.peers.values().filter(|e| e.conn == conn).count()
    }

    /// Consulta **todas** las semillas DNS, mezcla los resultados y los carga en la libreta
    /// con la semilla como origen.
    fn query_dns_seeds(self: &Arc<Self>) {
        let Some(resolver) = self.cfg.resolver.clone() else {
            return;
        };
        let me = self.clone();
        tokio::spawn(async move {
            let mut found: Vec<(String, std::net::IpAddr)> = Vec::new();
            for host in &me.cfg.dns_seeds {
                match resolver.resolve(host).await {
                    Ok(answers) => {
                        let ips = accept_answers(host, &answers, me.cfg.require_dnssec);
                        info!(seed = %host, n = ips.len(), "semilla DNS");
                        found.extend(ips.into_iter().map(|ip| (host.clone(), ip)));
                    }
                    Err(e) => warn!(seed = %host, "semilla DNS sin respuesta: {e}"),
                }
            }
            for i in (1..found.len()).rev() {
                found.swap(i, (rand_u64() % (i as u64 + 1)) as usize);
            }
            let now = unix_now();
            let mut st = me.state.lock();
            for (host, ip) in found {
                st.addrman.add(
                    &[AddrEntry {
                        time: now,
                        services: NODE_NETWORK,
                        addr: SocketAddr::new(ip, me.cfg.seed_port),
                    }],
                    seed_source(&host),
                    now,
                );
            }
        });
    }

    /// Arranque sin pares: semillas DNS y lista fija (ver [`crate::bootstrap`]).
    fn bootstrap(self: &Arc<Self>, st: &mut State, now: u64) {
        let healthy = st
            .peers
            .values()
            .any(|e| e.ready && matches!(e.conn, ConnType::OutboundFull | ConnType::BlockRelay));
        if healthy {
            // Con salientes sanas no se vuelven a usar las semillas.
            st.dns_done = true;
            st.fixed_done = true;
            return;
        }
        let t = self.cfg.timing;
        let elapsed = st.started.elapsed();
        if !st.dns_done
            && self.cfg.dnsseed
            && !self.cfg.dns_seeds.is_empty()
            && (st.addrman.len() < 1_000 || elapsed >= t.dns_delay)
        {
            st.dns_done = true;
            self.query_dns_seeds();
        }
        if !st.fixed_done
            && self.cfg.fixedseeds
            && !self.cfg.fixed_seeds.is_empty()
            && elapsed >= t.fixed_delay
        {
            st.fixed_done = true;
            info!(
                "sin salientes a los {:?}: se usa la lista fija",
                t.fixed_delay
            );
            let list: Vec<AddrEntry> = self
                .cfg
                .fixed_seeds
                .iter()
                .map(|a| AddrEntry {
                    time: now,
                    services: NODE_NETWORK,
                    addr: *a,
                })
                .collect();
            st.addrman.add(&list, seed_source("fixed-seeds"), now);
        }
    }

    /// Revisión periódica: abre las conexiones que falten.
    fn maintain(self: &Arc<Self>) {
        let now = unix_now();
        let t = self.cfg.timing;
        let bounds = ManualRetry::bounds(&t);
        let mut st = self.state.lock();
        st.addrman.resolve_collisions(now);

        // Solo `connect`: nada más.
        if !self.cfg.connect.is_empty() {
            for a in self.cfg.connect.clone() {
                if !st.peers.contains_key(&a) && ManualRetry::due(st.manual_tries.get(&a), now) {
                    let r =
                        ManualRetry::after_attempt(st.manual_tries.get(&a).copied(), now, bounds);
                    st.manual_tries.insert(a, r);
                    self.open(&mut st, a, ConnType::Manual, now);
                }
            }
            return;
        }

        // Manuales: `addnode` permanentes y `onetry` una sola vez.
        for a in st.addnode.clone() {
            if !st.peers.contains_key(&a) && ManualRetry::due(st.manual_tries.get(&a), now) {
                let r = ManualRetry::after_attempt(st.manual_tries.get(&a).copied(), now, bounds);
                st.manual_tries.insert(a, r);
                self.open(&mut st, a, ConnType::Manual, now);
            }
        }
        for a in std::mem::take(&mut st.onetry) {
            if !st.peers.contains_key(&a) {
                self.open(&mut st, a, ConnType::Manual, now);
            }
        }

        self.bootstrap(&mut st, now);

        // Semillas de la configuración, si la libreta está vacía.
        if st.addrman.is_empty() && !self.cfg.seeds.is_empty() {
            let list: Vec<AddrEntry> = self
                .cfg
                .seeds
                .iter()
                .map(|a| AddrEntry {
                    time: now,
                    services: NODE_NETWORK,
                    addr: *a,
                })
                .collect();
            st.addrman.add(&list, IpAddr::from([0, 0, 0, 0]), now);
        }

        // Anclas primero, como solo-bloques.
        for a in std::mem::take(&mut st.anchors) {
            if !st.peers.contains_key(&a) && !self.banman.is_banned(a.ip(), now) {
                self.open(&mut st, a, ConnType::BlockRelay, now);
            }
        }

        // Rotación anti-eclipse: punta quieta y alguien anunció más altura.
        let behind = st.peers.values().any(|e| {
            e.info
                .as_ref()
                .is_some_and(|i| i.start_height > st.tip_height)
        });
        if now.saturating_sub(st.tip_changed_at) >= t.stale_tip.as_secs() && behind {
            if !st.extra_outbound {
                info!("punta sin avanzar: se abre una saliente extra");
            }
            st.extra_outbound = true;
        }

        let policy = OutboundPolicy {
            allow_same_netgroup: self.allow_same_netgroup,
            retry_base_secs: t.retry_base.as_secs(),
        };
        let want_full = self.cfg.outbound_full + usize::from(st.extra_outbound);
        for (conn, want) in [
            (ConnType::OutboundFull, want_full),
            (ConnType::BlockRelay, self.cfg.block_relay),
        ] {
            while Self::count(&st, conn) < want {
                let connected: Vec<SocketAddr> = st
                    .peers
                    .iter()
                    .filter(|(_, e)| {
                        matches!(e.conn, ConnType::OutboundFull | ConnType::BlockRelay)
                    })
                    .map(|(a, _)| *a)
                    .collect();
                let mut skip: HashSet<SocketAddr> = st.peers.keys().copied().collect();
                skip.extend(self.local.iter().copied());
                let Some(a) =
                    next_outbound(&st.addrman, &connected, &self.banman, &skip, policy, now)
                else {
                    break;
                };
                self.open(&mut st, a, conn, now);
            }
        }

        // Conexión de prueba, cuando las salientes están completas.
        let full = Self::count(&st, ConnType::OutboundFull) >= self.cfg.outbound_full;
        if full && now.saturating_sub(st.last_feeler) >= t.feeler_interval.as_secs() {
            st.last_feeler = now;
            let busy: HashSet<SocketAddr> = st.peers.keys().copied().collect();
            let target = st.addrman.select_tried_collision().or_else(|| {
                st.addrman
                    .select_where(true, now, |i| !busy.contains(&i.addr))
            });
            if let Some(a) = target
                && !st.peers.contains_key(&a)
                && !self.local.contains(&a)
                && !self.banman.is_banned(a.ip(), now)
            {
                self.open(&mut st, a, ConnType::Feeler, now);
            }
        }

        if now.saturating_sub(st.last_dump) >= t.dump_interval.as_secs() {
            st.last_dump = now;
            self.save_peers(&st);
        }
    }

    fn save_peers(&self, st: &State) {
        if let Some(p) = peers_path(&self.cfg)
            && let Err(e) = st.addrman.save(&p)
        {
            warn!("no se pudo guardar peers.dat: {e}");
        }
    }

    /// El nodo avisa que su punta cambió.
    pub fn set_tip(&self, height: u64) {
        // La altura que anuncia `version` (compartida por todas las conexiones).
        self.ctx_full
            .height
            .store(height, std::sync::atomic::Ordering::Relaxed);
        let mut st = self.state.lock();
        if height != st.tip_height {
            st.tip_height = height;
            st.tip_changed_at = unix_now();
            st.extra_outbound = false;
            // Si sobra una saliente (la extra), se cierra la más nueva.
            let n = Self::count(&st, ConnType::OutboundFull);
            if n > self.cfg.outbound_full
                && let Some(e) = st
                    .peers
                    .values()
                    .filter(|e| e.conn == ConnType::OutboundFull)
                    .max_by_key(|e| e.started)
            {
                e.close.notify_one();
            }
        }
        self.ctx_full.height.store(height, Ordering::Relaxed);
    }

    /// Guarda `peers.dat` y las anclas. Llamar al apagar.
    pub fn shutdown(&self) {
        let st = self.state.lock();
        self.save_peers(&st);
        let anchors: Vec<SocketAddr> = st
            .peers
            .iter()
            .filter(|(_, e)| e.conn == ConnType::BlockRelay && e.ready)
            .map(|(a, _)| *a)
            .collect();
        if let Some(p) = anchors_path(&self.cfg)
            && !anchors.is_empty()
            && let Err(e) = store::write_atomic(&p, &encode_anchors(&anchors))
        {
            warn!("no se pudo guardar anchors.dat: {e}");
        }
        for e in st.peers.values() {
            e.close.notify_one();
        }
    }

    /// Filas para `getpeerinfo`.
    pub fn peer_info(&self) -> Vec<PeerSnapshot> {
        let st = self.state.lock();
        let mut v: Vec<PeerSnapshot> = st
            .peers
            .iter()
            .map(|(a, e)| {
                let s = e.stats.as_deref();
                let ping = s.map(|s| s.ping_ms.load(Ordering::Relaxed));
                PeerSnapshot {
                    addr: a.to_string(),
                    inbound: e.conn == ConnType::Inbound,
                    connection_type: e.conn,
                    ready: e.ready,
                    version: e.info.as_ref().map(|i| i.version),
                    start_height: e.info.as_ref().map(|i| i.start_height),
                    services: e.info.as_ref().map(|i| i.services),
                    misbehavior: s.map_or(0, |s| s.total_score()),
                    bytes_sent: s.map_or(0, |s| s.bytes_sent.load(Ordering::Relaxed)),
                    bytes_recv: s.map_or(0, |s| s.bytes_recv.load(Ordering::Relaxed)),
                    ping_ms: ping.filter(|p| *p != u64::MAX),
                    conn_secs: e.started.elapsed().as_secs(),
                }
            })
            .collect();
        v.sort_by(|a, b| a.addr.cmp(&b.addr));
        v
    }

    /// Conexiones listas.
    pub fn connection_count(&self) -> usize {
        self.state.lock().peers.values().filter(|e| e.ready).count()
    }

    /// Salientes listas de un tipo.
    pub fn ready_count(&self, conn: ConnType) -> usize {
        self.state
            .lock()
            .peers
            .values()
            .filter(|e| e.ready && e.conn == conn)
            .count()
    }

    /// Direcciones en la libreta.
    pub fn known_addresses(&self) -> usize {
        self.state.lock().addrman.len()
    }

    /// RPC `addnode <addr> add|remove|onetry`.
    pub fn add_node(&self, addr: SocketAddr, cmd: &str) -> Result<(), String> {
        let mut st = self.state.lock();
        match cmd {
            "add" => {
                if st.addnode.contains(&addr) {
                    return Err("ya estaba agregado".into());
                }
                st.addnode.push(addr);
            }
            "remove" => {
                let before = st.addnode.len();
                st.addnode.retain(|a| *a != addr);
                if st.addnode.len() == before {
                    return Err("no estaba agregado".into());
                }
            }
            "onetry" => st.onetry.push(addr),
            other => return Err(format!("comando desconocido: {other}")),
        }
        Ok(())
    }

    /// RPC `setban <ip> add [segundos]`: banea y corta sus conexiones.
    pub fn ban(&self, ip: IpAddr, secs: Option<u64>) {
        let now = unix_now();
        match secs {
            Some(s) => self.banman.ban_until(ip, now.saturating_add(s), now),
            None => self.banman.ban(ip, now),
        }
        let ip = canonical_ip(ip);
        for (a, e) in &self.state.lock().peers {
            if canonical_ip(a.ip()) == ip {
                e.close.notify_one();
            }
        }
    }

    /// Corta la conexión con `addr` (sin banear).
    pub fn disconnect(&self, addr: SocketAddr) {
        if let Some(e) = self.state.lock().peers.get(&addr) {
            e.close.notify_one();
        }
    }

    /// Suma puntos de mal comportamiento detectados por el nodo (no por el protocolo de pares).
    /// Al llegar a [`crate::banman::BAN_THRESHOLD`] castiga como [`Self::punish`].
    pub fn misbehave(&self, addr: SocketAddr, m: crate::banman::Misbehavior, reason: &str) {
        let total = {
            let st = self.state.lock();
            let Some(e) = st.peers.get(&addr) else {
                return;
            };
            match &e.stats {
                Some(s) => {
                    s.node_score.fetch_add(m.weight(), Ordering::Relaxed);
                    s.total_score()
                }
                None => m.weight(),
            }
        };
        if total >= crate::banman::BAN_THRESHOLD {
            self.punish(addr, reason);
        }
    }

    /// Un par mandó datos de consenso inválidos (encabezados o bloques): se banea su IP 24 h.
    /// En regtest (todos en 127.0.0.1) solo se corta esa conexión.
    pub fn punish(&self, addr: SocketAddr, reason: &str) {
        warn!(%addr, reason, "par castigado");
        if self.allow_same_netgroup {
            self.disconnect(addr);
        } else {
            self.ban(addr.ip(), None);
        }
    }

    /// Lista de baneos.
    pub fn banman(&self) -> &BanMan {
        &self.banman
    }
}

fn now_f() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn relay_addr(st: &State, from: SocketAddr, list: &[AddrEntry]) {
    let mut targets: Vec<&PeerEntry> = st
        .peers
        .iter()
        .filter(|(a, e)| **a != from && e.ready && e.conn.relays())
        .map(|(_, e)| e)
        .collect();
    for i in (1..targets.len()).rev() {
        let j = (rand_u64() % (i as u64 + 1)) as usize;
        targets.swap(i, j);
    }
    for e in targets.into_iter().take(2) {
        if let Some(s) = &e.sender {
            let _ = s.try_send(Message::Addr(list.to_vec()));
        }
    }
}

impl InboundPolicy for ConnMan {
    fn admit(&self, addr: SocketAddr) -> Option<Arc<Notify>> {
        let now = unix_now();
        let mut st = self.state.lock();
        let ip = canonical_ip(addr.ip());
        let inbound: Vec<(&SocketAddr, &PeerEntry)> = st
            .peers
            .iter()
            .filter(|(_, e)| e.conn == ConnType::Inbound && !e.evicting)
            .collect();
        let same_ip = inbound
            .iter()
            .filter(|(a, _)| canonical_ip(a.ip()) == ip)
            .count();
        if same_ip >= self.cfg.max_inbound_per_ip {
            debug!(%addr, "demasiadas entrantes desde la misma IP");
            return None;
        }
        if inbound.len() >= self.cfg.max_inbound {
            let candidates: Vec<EvictionCandidate> = inbound
                .iter()
                .filter(|(_, e)| e.ready)
                .map(|(a, e)| EvictionCandidate {
                    addr: **a,
                    connected_at: e.connected_at,
                    min_ping_ms: e
                        .stats
                        .as_ref()
                        .map_or(u64::MAX, |s| s.ping_ms.load(Ordering::Relaxed)),
                    last_block: e.last_block,
                    last_tx: e.last_tx,
                    keyed_group: {
                        let g = ip_group(a.ip());
                        let mut h = st.group_key;
                        for b in g {
                            h = h.rotate_left(5) ^ u64::from(b).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                        }
                        h
                    },
                })
                .collect();
            let victim = select_eviction(candidates)?;
            if let Some(e) = st.peers.get_mut(&victim) {
                info!(%victim, "entrantes llenas: se desaloja");
                e.evicting = true;
                e.close.notify_one();
            }
        }
        let close = Arc::new(Notify::new());
        st.peers.insert(
            addr,
            PeerEntry {
                conn: ConnType::Inbound,
                connected_at: now,
                started: Instant::now(),
                ready: false,
                ready_at: 0,
                evicting: false,
                info: None,
                sender: None,
                stats: None,
                close: close.clone(),
                last_block: 0,
                last_tx: 0,
                getaddr_answered: false,
                addr_limiter: AddrRateLimiter::new(now_f()),
            },
        );
        Some(close)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantic_consensus::ChainParams;

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn allow_same_netgroup_solo_en_regtest() {
        assert!(!ChainParams::mainnet().allow_same_netgroup);
        assert!(!ChainParams::testnet().allow_same_netgroup);
        assert!(ChainParams::regtest().allow_same_netgroup);
    }

    /// 127.0.0.1 recibida por gossip (`addr`) solo entra en la libreta de regtest. El gestor
    /// arma la libreta con `params.allow_same_netgroup`, igual que aquí.
    #[test]
    fn localhost_por_gossip_solo_en_regtest() {
        let local: SocketAddr = "127.0.0.1:29733".parse().unwrap();
        let entry = AddrEntry {
            time: NOW,
            services: NODE_NETWORK,
            addr: local,
        };
        for p in [
            ChainParams::mainnet(),
            ChainParams::testnet(),
            ChainParams::regtest(),
        ] {
            let mut am = AddrMan::with_key([9; 32], p.allow_same_netgroup);
            let added = am.add(&[entry], IpAddr::from([127, 0, 0, 1]), NOW);
            let regtest = p.network == quantic_consensus::Network::Regtest;
            assert_eq!(added == 1, regtest, "{:?}", p.network);
            assert_eq!(am.get(&local).is_some(), regtest, "{:?}", p.network);
        }
    }

    const LIMITES: (u64, u64) = (5, 60);

    /// Sin enlace, los reintentos esperan 5, 10, 20, 40 y luego 60 s, nunca más.
    #[test]
    fn reintento_manual_crece_de_5_a_60() {
        let mut now = NOW;
        let mut r: Option<ManualRetry> = None;
        assert!(
            ManualRetry::due(r.as_ref(), now),
            "el primer intento es inmediato"
        );
        let mut esperas = Vec::new();
        for _ in 0..8 {
            let next = ManualRetry::after_attempt(r, now, LIMITES);
            esperas.push(next.next - now);
            assert!(!ManualRetry::due(Some(&next), next.next - 1));
            assert!(ManualRetry::due(Some(&next), next.next));
            now = next.next;
            r = Some(next);
        }
        assert_eq!(esperas, [5, 10, 20, 40, 60, 60, 60, 60]);
    }

    /// Un par que acepta y corta enseguida no consigue que lo reintentemos más seguido: la
    /// espera sigue creciendo. Solo un enlace que duró el máximo vuelve al mínimo.
    #[test]
    fn reintento_manual_vuelve_al_minimo_solo_tras_un_enlace_estable() {
        let mut r = None;
        let mut now = NOW;
        for _ in 0..4 {
            let n = ManualRetry::after_attempt(r, now, LIMITES);
            now = n.next;
            r = Some(n);
        }
        assert_eq!(r.unwrap().wait, 60);
        // Enlace corto (listo 3 s): sin cambios.
        assert_eq!(ManualRetry::after_close(r, 3, now, LIMITES), r);
        assert_eq!(ManualRetry::after_close(r, 59, now, LIMITES), r);
        // Enlace estable (60 s o más): de vuelta a 5 s, y luego 10.
        let reset = ManualRetry::after_close(r, 60, now, LIMITES).unwrap();
        assert_eq!(reset.next, now + 5);
        let n = ManualRetry::after_attempt(Some(reset), reset.next, LIMITES);
        assert_eq!(n.next - reset.next, 10);
    }

    /// Nunca se reintenta más seguido que antes una vez alcanzado el tope, y el mínimo no puede
    /// quedar en 0 ni por encima del máximo (las pruebas usan un máximo de 1 s).
    #[test]
    fn limites_del_reintento_manual() {
        let t = Timing::default();
        assert_eq!(ManualRetry::bounds(&t), (5, 60));
        let rapido = Timing {
            manual_retry: Duration::from_secs(1),
            ..Timing::default()
        };
        assert_eq!(ManualRetry::bounds(&rapido), (1, 1));
        let cero = Timing {
            manual_retry: Duration::from_secs(60),
            manual_retry_min: Duration::ZERO,
            ..Timing::default()
        };
        assert_eq!(ManualRetry::bounds(&cero), (1, 60));
    }

    #[test]
    fn nunca_mas_de_2_por_grupo_en_mainnet() {
        let mut am = AddrMan::with_key([3; 32], false);
        // 1.000 direcciones al azar concentradas en 20 grupos /16.
        for i in 0..1_000u64 {
            let r = rand_u64();
            let a = SocketAddr::from(([30 + (i % 20) as u8, 7, (r >> 8) as u8, r as u8], 9733));
            am.add(
                &[AddrEntry {
                    time: NOW,
                    services: 1,
                    addr: a,
                }],
                IpAddr::from([(i % 250) as u8 + 1, (i / 250) as u8, 0, 1]),
                NOW,
            );
        }
        let ban = BanMan::in_memory();
        let policy = OutboundPolicy {
            allow_same_netgroup: ChainParams::mainnet().allow_same_netgroup,
            retry_base_secs: 600,
        };
        let mut connected = Vec::new();
        while connected.len() < 12 {
            let Some(a) = next_outbound(&am, &connected, &ban, &HashSet::new(), policy, NOW) else {
                break;
            };
            connected.push(a);
        }
        assert_eq!(connected.len(), 12);
        let mut per: HashMap<Vec<u8>, usize> = HashMap::new();
        for c in &connected {
            *per.entry(net_group(c)).or_default() += 1;
        }
        assert!(
            per.values().all(|n| *n <= MAX_OUTBOUND_PER_GROUP),
            "{per:?}"
        );
        // Con solo 2 grupos disponibles no pasa de 4 salientes.
        let mut am2 = AddrMan::with_key([4; 32], false);
        for i in 0..200u8 {
            am2.add(
                &[AddrEntry {
                    time: NOW,
                    services: 1,
                    addr: SocketAddr::from(([40 + i % 2, 1, i, 1], 9733)),
                }],
                IpAddr::from([i, 1, 1, 1]),
                NOW,
            );
        }
        let mut c2 = Vec::new();
        while let Some(a) = next_outbound(&am2, &c2, &ban, &HashSet::new(), policy, NOW) {
            c2.push(a);
        }
        assert_eq!(c2.len(), 4);
    }

    #[test]
    fn regtest_permite_el_mismo_grupo() {
        let mut am = AddrMan::with_key([5; 32], true);
        for p in 1..=12u16 {
            am.add(
                &[AddrEntry {
                    time: NOW,
                    services: 1,
                    addr: SocketAddr::from(([127, 0, 0, 1], 30_000 + p)),
                }],
                IpAddr::from([127, 0, 0, 1]),
                NOW,
            );
        }
        let policy = OutboundPolicy {
            allow_same_netgroup: true,
            retry_base_secs: 600,
        };
        let ban = BanMan::in_memory();
        let mut c = Vec::new();
        while let Some(a) = next_outbound(&am, &c, &ban, &HashSet::new(), policy, NOW) {
            c.push(a);
        }
        assert_eq!(c.len(), 12);
    }

    #[test]
    fn direccion_fallida_espera_10_min_y_luego_el_doble() {
        let mut am = AddrMan::with_key([6; 32], false);
        let a = SocketAddr::from(([8, 8, 8, 8], 9733));
        am.add(
            &[AddrEntry {
                time: NOW,
                services: 1,
                addr: a,
            }],
            IpAddr::from([1, 1, 1, 1]),
            NOW,
        );
        let policy = OutboundPolicy {
            allow_same_netgroup: false,
            retry_base_secs: 600,
        };
        let ban = BanMan::in_memory();
        let s = HashSet::new();
        am.attempt(&a, true, NOW);
        assert_eq!(next_outbound(&am, &[], &ban, &s, policy, NOW + 599), None);
        assert_eq!(
            next_outbound(&am, &[], &ban, &s, policy, NOW + 600),
            Some(a)
        );
        am.attempt(&a, true, NOW + 600);
        assert_eq!(
            next_outbound(&am, &[], &ban, &s, policy, NOW + 600 + 1199),
            None
        );
        assert_eq!(
            next_outbound(&am, &[], &ban, &s, policy, NOW + 600 + 1200),
            Some(a)
        );
        // Baneada: nunca.
        ban.ban(a.ip(), NOW);
        assert_eq!(next_outbound(&am, &[], &ban, &s, policy, NOW + 9_999), None);
    }

    fn cand(i: u32, group: u8) -> EvictionCandidate {
        EvictionCandidate {
            addr: SocketAddr::from(([50, group, (i >> 8) as u8, i as u8], 1000)),
            connected_at: 1_000 + u64::from(i),
            min_ping_ms: 1_000 + u64::from(i),
            last_block: 0,
            last_tx: 0,
            keyed_group: u64::from(group),
        }
    }

    #[test]
    fn desalojo_protege_y_elige_el_grupo_mas_grande() {
        // 40 entrantes: 30 de un mismo /16 (un atacante) y 10 de grupos distintos.
        let mut v: Vec<EvictionCandidate> = (0..30).map(|i| cand(i, 1)).collect();
        v.extend((30..40).map(|i| cand(i, 10 + i as u8)));
        // El par más rápido, el que dio un bloque y el que dio una tx están protegidos.
        if let Some(c) = v.get_mut(35) {
            c.min_ping_ms = 1;
        }
        if let Some(c) = v.get_mut(29) {
            c.last_block = 9_999;
        }
        if let Some(c) = v.get_mut(28) {
            c.last_tx = 9_999;
        }
        let victim = select_eviction(v.clone());
        let Some(victim) = victim else { unreachable!() };
        // Sale del grupo del atacante y nunca es uno de los protegidos.
        assert_eq!(net_group(&victim), vec![4, 50, 1]);
        for protected in [29, 28, 35] {
            assert_ne!(Some(victim), v.get(protected).map(|c| c.addr));
        }
        // Es la más nueva de las que quedaron sin protección (la mitad más antigua se protege).
        let victim_age = v.iter().find(|c| c.addr == victim).map(|c| c.connected_at);
        assert!(
            victim_age.is_some_and(|t| t >= 1_000 + 15),
            "{victim_age:?}"
        );
    }

    #[test]
    fn desalojo_sin_candidatos_rechaza() {
        // Pocas entrantes: todas protegidas, la nueva se rechaza.
        let v: Vec<EvictionCandidate> = (0..4).map(|i| cand(i, i as u8)).collect();
        assert_eq!(select_eviction(v), None);
        assert_eq!(select_eviction(Vec::new()), None);
    }

    #[test]
    fn anclas_ida_y_vuelta() {
        let a = vec![
            SocketAddr::from(([8, 8, 8, 8], 9733)),
            "[2001:4860::1]:9733"
                .parse()
                .unwrap_or_else(|_| SocketAddr::from(([1, 1, 1, 1], 1))),
        ];
        assert_eq!(decode_anchors(&encode_anchors(&a)).ok(), Some(a));
        assert!(decode_anchors(b"basura").is_err());
    }
}
