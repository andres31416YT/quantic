//! Conexión con un par: apretón de manos cifrado, `version`/`verack`, latidos y despacho de
//! mensajes al nodo.
//!
//! La lógica vive en [`PeerFsm`], una máquina de estados pura (recibe mensajes y el reloj,
//! devuelve [`Action`]s), para poder probar cada transición y cada plazo sin sockets ni
//! esperas reales. [`run_peer`] solo la conecta con el transporte.
//!
//! ```text
//! Conectado ──version──▶ VersiónRecibida ──verack──▶ Listo
//! ```
//! Antes de `Listo` solo se aceptan `version` y `verack`; cualquier otro mensaje suma
//! [`Misbehavior::BeforeVerack`] y desconecta.
use std::{
    collections::HashSet,
    fmt,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_consensus::ChainParams;
use quantic_primitives::DecodeError;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Notify, mpsc},
};
use tracing::{debug, info, warn};

use crate::{
    banman::{BAN_THRESHOLD, BanMan, Misbehavior},
    limiter::HandshakePermit,
    message::{MIN_PEER_PROTO_VERSION, Message, PROTOCOL_VERSION, TAG_ADDR},
    transport::{accept, cipher::TransportError, connect},
};

/// Bit de servicio: nodo completo.
pub const NODE_NETWORK: u64 = 1;
/// Servicio: nodo podado que sirve al menos los últimos 1.440 bloques (2 días), como
/// `NODE_NETWORK_LIMITED` de Bitcoin. Va **sin** [`NODE_NETWORK`].
pub const NODE_NETWORK_LIMITED: u64 = 1 << 10;

/// Plazos de una conexión.
#[derive(Clone, Copy, Debug)]
pub struct Timeouts {
    /// Apretón de manos cifrado + `version`/`verack`.
    pub handshake: Duration,
    /// Cada cuánto se manda `ping`.
    pub ping_interval: Duration,
    /// Sin `pong` en este plazo, se desconecta.
    pub ping_timeout: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            handshake: Duration::from_secs(60),
            ping_interval: Duration::from_secs(2 * 60),
            ping_timeout: Duration::from_secs(20 * 60),
        }
    }
}

/// Nonces de nuestros `version` en curso, para detectar que nos conectamos a nosotros mismos.
#[derive(Default)]
pub struct LocalNonces(Mutex<HashSet<u64>>);

impl LocalNonces {
    /// Registra un nonce nuevo (aleatorio, distinto de los vigentes).
    pub fn issue(&self) -> Result<u64, quantic_crypto::CryptoError> {
        let mut set = self.0.lock();
        loop {
            let n = u64::from_le_bytes(quantic_crypto::rng::array::<8>()?);
            if set.insert(n) {
                return Ok(n);
            }
        }
    }
    /// ¿Es uno de los nuestros?
    pub fn contains(&self, n: u64) -> bool {
        self.0.lock().contains(&n)
    }
    /// Lo libera al cerrar la conexión.
    pub fn release(&self, n: u64) {
        self.0.lock().remove(&n);
    }
}

/// Estado del apretón de manos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Transporte cifrado listo, esperando `version`.
    Connected,
    /// `version` recibida y `verack` enviado; esperando su `verack`.
    VersionReceived,
    /// Ambos lados confirmaron: se aceptan todos los mensajes.
    Ready,
}

/// Lo que el par dijo en su `version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerInfo {
    /// Versión del protocolo.
    pub version: u32,
    /// Servicios.
    pub services: u64,
    /// Altura al conectar.
    pub start_height: u64,
    /// Su reloj al conectar.
    pub timestamp: u64,
    /// Dirección con la que se anuncia.
    pub addr_from: SocketAddr,
    /// ¿Quiere transacciones?
    pub relay: bool,
}

/// Motivo de desconexión.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Disconnect {
    /// No terminó el apretón de manos a tiempo.
    HandshakeTimeout,
    /// No respondió el `ping` a tiempo.
    PingTimeout,
    /// Nos conectamos a nosotros mismos.
    SelfConnection,
    /// Versión de protocolo por debajo del mínimo.
    Obsolete(u32),
    /// Mensaje fuera de orden en el apretón de manos.
    ProtocolViolation,
    /// Puntaje de mal comportamiento al tope: se banea.
    Banned,
    /// Error del transporte (trama inválida, conexión cerrada).
    Transport(String),
    /// El nodo cerró la conexión.
    Local,
}

impl fmt::Display for Disconnect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Disconnect::HandshakeTimeout => f.write_str("apretón de manos vencido"),
            Disconnect::PingTimeout => f.write_str("sin pong a tiempo"),
            Disconnect::SelfConnection => f.write_str("autoconexión"),
            Disconnect::Obsolete(v) => write!(f, "versión de protocolo {v} obsoleta"),
            Disconnect::ProtocolViolation => f.write_str("mensaje antes de verack"),
            Disconnect::Banned => f.write_str("mal comportamiento: baneado"),
            Disconnect::Transport(e) => write!(f, "transporte: {e}"),
            Disconnect::Local => f.write_str("cerrado por el nodo"),
        }
    }
}

/// Acción que pide la máquina de estados.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Enviar un mensaje al par.
    Send(Message),
    /// Entregar un mensaje al nodo.
    Deliver(Message),
    /// El apretón de manos terminó.
    Ready(PeerInfo),
    /// Banear la IP del par.
    Ban,
    /// Cortar la conexión.
    Disconnect(Disconnect),
}

/// Máquina de estados de una conexión. Los instantes son tiempo transcurrido desde un
/// origen cualquiera (monótono).
pub struct PeerFsm {
    state: State,
    started: Duration,
    our_nonce: u64,
    nonces: Arc<LocalNonces>,
    timeouts: Timeouts,
    score: u32,
    info: Option<PeerInfo>,
    ping: Option<(u64, Duration)>,
    last_ping: Duration,
    latency: Option<Duration>,
}

impl Drop for PeerFsm {
    fn drop(&mut self) {
        self.nonces.release(self.our_nonce);
    }
}

/// Lo que mandamos en nuestro `version`.
#[derive(Clone, Copy, Debug)]
pub struct OurVersion {
    /// Altura de nuestra punta.
    pub height: u64,
    /// Reloj (segundos Unix).
    pub timestamp: u64,
    /// Dirección con la que nos anunciamos.
    pub addr_from: SocketAddr,
    /// ¿Queremos transacciones?
    pub relay: bool,
    /// Servicios que ofrecemos ([`NODE_NETWORK`] o [`NODE_NETWORK_LIMITED`]).
    pub services: u64,
}

impl PeerFsm {
    /// Nueva conexión en el instante `now`. Devuelve la máquina y el `version` a enviar.
    pub fn start(
        now: Duration,
        nonces: Arc<LocalNonces>,
        timeouts: Timeouts,
        ours: OurVersion,
    ) -> Result<(Self, Message), quantic_crypto::CryptoError> {
        let our_nonce = nonces.issue()?;
        let version = Message::Version {
            version: PROTOCOL_VERSION,
            services: ours.services,
            height: ours.height,
            timestamp: ours.timestamp,
            addr_from: ours.addr_from,
            nonce: our_nonce,
            relay: ours.relay,
        };
        let fsm = Self {
            state: State::Connected,
            started: now,
            our_nonce,
            nonces,
            timeouts,
            score: 0,
            info: None,
            ping: None,
            last_ping: now,
            latency: None,
        };
        Ok((fsm, version))
    }

    /// Estado actual.
    pub fn state(&self) -> State {
        self.state
    }
    /// Puntaje de mal comportamiento acumulado.
    pub fn score(&self) -> u32 {
        self.score
    }
    /// Latencia del último `ping` respondido.
    pub fn latency(&self) -> Option<Duration> {
        self.latency
    }
    /// Lo que el par anunció.
    pub fn info(&self) -> Option<&PeerInfo> {
        self.info.as_ref()
    }

    /// Suma una falta. Si llega al tope, banea y desconecta.
    pub fn misbehave(&mut self, m: Misbehavior) -> Vec<Action> {
        self.score = self.score.saturating_add(m.weight());
        if self.score >= BAN_THRESHOLD {
            vec![Action::Ban, Action::Disconnect(Disconnect::Banned)]
        } else {
            Vec::new()
        }
    }

    fn violation(&mut self) -> Vec<Action> {
        let mut a = self.misbehave(Misbehavior::BeforeVerack);
        if a.is_empty() {
            a.push(Action::Disconnect(Disconnect::ProtocolViolation));
        }
        a
    }

    /// Una trama que no se pudo decodificar. `tag` es su primer byte.
    pub fn on_decode_error(&mut self, tag: Option<u8>, e: &DecodeError) -> Vec<Action> {
        match (tag, e) {
            // `addr` demasiado grande: se ignora y suma 20 (como Bitcoin Core).
            (Some(TAG_ADDR), DecodeError::TooLong(_)) => self.misbehave(Misbehavior::AddrOversize),
            _ => self.misbehave(Misbehavior::Malformed),
        }
    }

    /// Un mensaje recibido en el instante `now`.
    pub fn on_message(&mut self, msg: Message, now: Duration) -> Vec<Action> {
        match (self.state, msg) {
            (
                State::Connected,
                Message::Version {
                    version,
                    services,
                    height,
                    timestamp,
                    addr_from,
                    nonce,
                    relay,
                },
            ) => {
                if self.nonces.contains(nonce) {
                    return vec![Action::Disconnect(Disconnect::SelfConnection)];
                }
                if version < MIN_PEER_PROTO_VERSION {
                    return vec![Action::Disconnect(Disconnect::Obsolete(version))];
                }
                self.info = Some(PeerInfo {
                    version,
                    services,
                    start_height: height,
                    timestamp,
                    addr_from,
                    relay,
                });
                self.state = State::VersionReceived;
                vec![Action::Send(Message::Verack)]
            }
            (State::VersionReceived, Message::Verack) => {
                self.state = State::Ready;
                self.last_ping = now;
                match self.info.clone() {
                    Some(i) => vec![Action::Ready(i)],
                    None => vec![Action::Disconnect(Disconnect::ProtocolViolation)],
                }
            }
            (State::VersionReceived | State::Ready, Message::Version { .. })
            | (State::Ready, Message::Verack) => self.misbehave(Misbehavior::DuplicateHandshake),
            (State::Connected | State::VersionReceived, _) => self.violation(),
            (State::Ready, Message::Ping(n)) => vec![Action::Send(Message::Pong(n))],
            (State::Ready, Message::Pong(n)) => {
                if let Some((sent_nonce, sent_at)) = self.ping
                    && sent_nonce == n
                {
                    self.latency = Some(now.saturating_sub(sent_at));
                    self.ping = None;
                }
                Vec::new()
            }
            (State::Ready, m) => vec![Action::Deliver(m)],
        }
    }

    /// Paso del reloj: plazos del apretón de manos y latidos.
    pub fn on_tick(&mut self, now: Duration) -> Vec<Action> {
        if self.state != State::Ready {
            if now.saturating_sub(self.started) >= self.timeouts.handshake {
                return vec![Action::Disconnect(Disconnect::HandshakeTimeout)];
            }
            return Vec::new();
        }
        if let Some((_, sent_at)) = self.ping {
            if now.saturating_sub(sent_at) >= self.timeouts.ping_timeout {
                return vec![Action::Disconnect(Disconnect::PingTimeout)];
            }
            return Vec::new();
        }
        if now.saturating_sub(self.last_ping) >= self.timeouts.ping_interval {
            let Ok(nonce) = quantic_crypto::rng::array::<8>().map(u64::from_le_bytes) else {
                return Vec::new();
            };
            self.ping = Some((nonce, now));
            self.last_ping = now;
            return vec![Action::Send(Message::Ping(nonce))];
        }
        Vec::new()
    }
}

/// Contadores de una conexión, para `getpeerinfo`.
#[derive(Default, Debug)]
pub struct PeerStats {
    /// Bytes enviados (carga, sin cifrado).
    pub bytes_sent: AtomicU64,
    /// Bytes recibidos (carga, sin cifrado).
    pub bytes_recv: AtomicU64,
    /// Latencia del último ping en ms (`u64::MAX` = todavía no hay).
    pub ping_ms: AtomicU64,
    /// Puntaje de mal comportamiento del protocolo de pares (lo reescribe la conexión).
    pub score: AtomicU32,
    /// Puntaje que suma el nodo (transacciones inválidas, etc.); no lo toca la conexión.
    pub node_score: AtomicU32,
}

impl PeerStats {
    /// Puntaje total.
    pub fn total_score(&self) -> u32 {
        self.score
            .load(Ordering::Relaxed)
            .saturating_add(self.node_score.load(Ordering::Relaxed))
    }
}

/// Evento hacia el nodo.
#[derive(Debug)]
pub enum PeerEvent {
    /// Apretón de manos terminado.
    Ready {
        /// Dirección del par.
        addr: SocketAddr,
        /// ¿La abrimos nosotros?
        outbound: bool,
        /// Lo que anunció.
        info: PeerInfo,
        /// ¿Se le retransmiten transacciones? Solo si los dos lados anunciaron `relay` y la
        /// conexión no es solo de bloques.
        tx_relay: bool,
        /// Canal para enviarle mensajes.
        sender: mpsc::Sender<Message>,
        /// Contadores.
        stats: Arc<PeerStats>,
    },
    /// Mensaje recibido de un par listo.
    Message(SocketAddr, Message),
    /// Par desconectado (con motivo).
    Disconnected(SocketAddr, String),
}

/// Todo lo compartido entre conexiones.
#[derive(Clone)]
pub struct PeerContext {
    /// Parámetros de la red.
    pub params: ChainParams,
    /// Altura de nuestra punta (la actualiza el nodo).
    pub height: Arc<AtomicU64>,
    /// Dirección con la que nos anunciamos.
    pub addr_from: SocketAddr,
    /// ¿Pedimos transacciones? (`false` en conexiones solo-bloques).
    pub relay: bool,
    /// Nonces propios.
    pub nonces: Arc<LocalNonces>,
    /// Baneos.
    pub banman: Arc<BanMan>,
    /// Plazos.
    pub timeouts: Timeouts,
    /// Servicios que ofrecemos ([`NODE_NETWORK`]; [`NODE_NETWORK_LIMITED`] si podamos).
    pub services: u64,
}

/// Segundos Unix actuales.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Cancela la tarea de lectura al salir, aunque esté bloqueada en el socket.
struct AbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Datos de una conexión concreta.
pub struct Link {
    /// Dirección del par.
    pub addr: SocketAddr,
    /// ¿La iniciamos nosotros?
    pub outbound: bool,
    /// Cupo del limitador (entrantes); se suelta al terminar el apretón de manos.
    pub permit: Option<HandshakePermit>,
    /// Corta la conexión desde afuera en cualquier momento (desalojo, conexión de prueba
    /// terminada, baneo por RPC).
    pub close: Arc<Notify>,
}

/// Activa `TCP_NODELAY` en una conexión P2P, entrante o saliente: cada trama sale en cuanto se
/// escribe, sin esperar el ACK de la anterior (Nagle). No cambia lo que se manda. Si el sistema
/// no lo permite, se sigue con la conexión como estaba y queda en el registro.
pub fn sin_nagle(s: &tokio::net::TcpStream, addr: SocketAddr) {
    if let Err(e) = s.set_nodelay(true) {
        debug!(%addr, "no se pudo activar TCP_NODELAY: {e}");
    }
}

/// Ejecuta una conexión hasta que se corte.
pub async fn run_peer<S>(
    stream: S,
    link: Link,
    ctx: Arc<PeerContext>,
    events: mpsc::Sender<PeerEvent>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let Link {
        addr,
        outbound,
        permit,
        close,
    } = link;
    let reason = tokio::select! {
        r = drive(stream, addr, outbound, &ctx, permit, &events) => r,
        () = close.notified() => Disconnect::Local,
    };
    match &reason {
        Disconnect::Banned => warn!(%addr, "par baneado por mal comportamiento"),
        Disconnect::Local | Disconnect::Transport(_) => debug!(%addr, "desconectado: {reason}"),
        r => info!(%addr, "desconectado: {r}"),
    }
    let _ = events
        .send(PeerEvent::Disconnected(addr, reason.to_string()))
        .await;
}

async fn drive<S>(
    stream: S,
    addr: SocketAddr,
    outbound: bool,
    ctx: &PeerContext,
    mut permit: Option<HandshakePermit>,
    events: &mpsc::Sender<PeerEvent>,
) -> Disconnect
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let origin = Instant::now();
    let session = if outbound {
        tokio::time::timeout(ctx.timeouts.handshake, connect(stream, ctx.params.magic)).await
    } else {
        tokio::time::timeout(ctx.timeouts.handshake, accept(stream, ctx.params.magic)).await
    };
    let mut session = match session {
        Err(_) => return Disconnect::HandshakeTimeout,
        Ok(Err(e)) => return Disconnect::Transport(e.to_string()),
        Ok(Ok(s)) => s,
    };
    let ours = OurVersion {
        height: ctx.height.load(Ordering::Relaxed),
        timestamp: unix_now(),
        addr_from: ctx.addr_from,
        relay: ctx.relay,
        services: ctx.services,
    };
    let (mut fsm, version) =
        match PeerFsm::start(origin.elapsed(), ctx.nonces.clone(), ctx.timeouts, ours) {
            Ok(x) => x,
            Err(e) => return Disconnect::Transport(e.to_string()),
        };
    let stats = Arc::new(PeerStats {
        ping_ms: AtomicU64::new(u64::MAX),
        ..PeerStats::default()
    });

    // La lectura va en su propia tarea: `recv` no es seguro de cancelar dentro de `select!`.
    let (frame_tx, mut frames) = mpsc::channel::<Result<Vec<u8>, TransportError>>(64);
    let mut reader = session.reader;
    let _reader = AbortOnDrop(tokio::spawn(async move {
        loop {
            let r = reader.recv().await;
            let stop = r.is_err();
            if frame_tx.send(r).await.is_err() || stop {
                return;
            }
        }
    }));
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(1024);
    let mut tick = tokio::time::interval(Duration::from_millis(250));

    let mut pending = vec![Action::Send(version)];
    loop {
        for action in pending.drain(..) {
            match action {
                Action::Send(m) => {
                    let b = m.encode();
                    stats
                        .bytes_sent
                        .fetch_add(b.len() as u64, Ordering::Relaxed);
                    if let Err(e) = session.writer.send(&b).await {
                        return Disconnect::Transport(e.to_string());
                    }
                }
                Action::Deliver(m) => {
                    if events.send(PeerEvent::Message(addr, m)).await.is_err() {
                        return Disconnect::Local;
                    }
                }
                Action::Ready(info) => {
                    // Apretón terminado: se libera el cupo del limitador.
                    drop(permit.take());
                    debug!(%addr, ?info, "par listo");
                    let ev = PeerEvent::Ready {
                        addr,
                        outbound,
                        tx_relay: ctx.relay && info.relay,
                        info,
                        sender: out_tx.clone(),
                        stats: stats.clone(),
                    };
                    if events.send(ev).await.is_err() {
                        return Disconnect::Local;
                    }
                }
                Action::Ban => ctx.banman.ban(addr.ip(), unix_now()),
                Action::Disconnect(r) => return r,
            }
        }
        stats.score.store(fsm.score(), Ordering::Relaxed);
        if let Some(l) = fsm.latency() {
            stats.ping_ms.store(
                l.as_millis().try_into().unwrap_or(u64::MAX),
                Ordering::Relaxed,
            );
        }
        tokio::select! {
            f = frames.recv() => match f {
                None => return Disconnect::Transport("lectura cerrada".into()),
                Some(Err(e)) => return Disconnect::Transport(e.to_string()),
                Some(Ok(frame)) => {
                    stats.bytes_recv.fetch_add(frame.len() as u64, Ordering::Relaxed);
                    pending = match Message::decode(&frame) {
                        Ok(m) => fsm.on_message(m, origin.elapsed()),
                        Err(e) => {
                            debug!(%addr, "mensaje inválido: {e}");
                            fsm.on_decode_error(frame.first().copied(), &e)
                        }
                    };
                }
            },
            m = out_rx.recv() => {
                // `out_tx` vive en este mismo bucle, así que el canal nunca se cierra.
                if let Some(m) = m && fsm.state() == State::Ready {
                    pending = vec![Action::Send(m)];
                }
            },
            _ = tick.tick() => pending = fsm.on_tick(origin.elapsed()),
        }
    }
}

#[cfg(test)]
mod tests_nodelay {
    #![allow(clippy::unwrap_used)]

    #[tokio::test]
    async fn sin_nagle_activa_tcp_nodelay() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let (saliente, entrante) = tokio::join!(tokio::net::TcpStream::connect(addr), l.accept());
        let (saliente, (entrante, de)) = (saliente.unwrap(), entrante.unwrap());
        assert!(!saliente.nodelay().unwrap() && !entrante.nodelay().unwrap());
        super::sin_nagle(&saliente, addr);
        super::sin_nagle(&entrante, de);
        assert!(saliente.nodelay().unwrap() && entrante.nodelay().unwrap());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    fn ours() -> OurVersion {
        OurVersion {
            height: 5,
            timestamp: 1,
            addr_from: SocketAddr::from(([127, 0, 0, 1], 1)),
            relay: true,
            services: NODE_NETWORK,
        }
    }

    fn fsm(nonces: &Arc<LocalNonces>) -> PeerFsm {
        let Ok((f, v)) = PeerFsm::start(S(0), nonces.clone(), Timeouts::default(), ours()) else {
            unreachable!("rng")
        };
        assert!(matches!(v, Message::Version { height: 5, .. }));
        f
    }

    fn their_version(nonce: u64, version: u32) -> Message {
        Message::Version {
            version,
            services: NODE_NETWORK,
            height: 77,
            timestamp: 2,
            addr_from: SocketAddr::from(([192, 0, 2, 1], 9733)),
            nonce,
            relay: false,
        }
    }

    fn ready(nonces: &Arc<LocalNonces>) -> PeerFsm {
        let mut f = fsm(nonces);
        f.on_message(their_version(1, PROTOCOL_VERSION), S(1));
        f.on_message(Message::Verack, S(1));
        assert_eq!(f.state(), State::Ready);
        f
    }

    #[test]
    fn version_luego_verack_llega_a_listo() {
        let n = Arc::new(LocalNonces::default());
        let mut f = fsm(&n);
        assert_eq!(f.state(), State::Connected);
        assert_eq!(
            f.on_message(their_version(1, PROTOCOL_VERSION), S(1)),
            vec![Action::Send(Message::Verack)]
        );
        assert_eq!(f.state(), State::VersionReceived);
        let a = f.on_message(Message::Verack, S(2));
        assert_eq!(f.state(), State::Ready);
        let [Action::Ready(info)] = a.as_slice() else {
            unreachable!("{a:?}")
        };
        assert_eq!(info.start_height, 77);
        assert!(!info.relay);
        // Ya listo, los demás mensajes pasan al nodo.
        assert_eq!(
            f.on_message(Message::GetAddr, S(3)),
            vec![Action::Deliver(Message::GetAddr)]
        );
    }

    #[test]
    fn mensaje_antes_de_verack_desconecta() {
        let n = Arc::new(LocalNonces::default());
        for before_version in [true, false] {
            let mut f = fsm(&n);
            if !before_version {
                f.on_message(their_version(1, PROTOCOL_VERSION), S(1));
            }
            let a = f.on_message(Message::Inv(Vec::new()), S(1));
            assert_eq!(a, vec![Action::Disconnect(Disconnect::ProtocolViolation)]);
            assert_eq!(f.score(), Misbehavior::BeforeVerack.weight());
        }
        // `verack` antes de `version` también es fuera de orden.
        let mut f = fsm(&n);
        assert_eq!(
            f.on_message(Message::Verack, S(1)),
            vec![Action::Disconnect(Disconnect::ProtocolViolation)]
        );
    }

    #[test]
    fn autoconexion_se_detecta() {
        let n = Arc::new(LocalNonces::default());
        let mut a = fsm(&n);
        let mut b = fsm(&n);
        // `b` recibe el version que mandó `a` (mismo proceso): nonce propio.
        let a_nonce = a.our_nonce;
        assert_eq!(
            b.on_message(their_version(a_nonce, PROTOCOL_VERSION), S(1)),
            vec![Action::Disconnect(Disconnect::SelfConnection)]
        );
        // Al cerrar, el nonce se libera.
        let b_nonce = b.our_nonce;
        drop(b);
        assert!(!n.contains(b_nonce));
        assert!(n.contains(a_nonce));
        let _ = a.on_tick(S(0));
    }

    #[test]
    fn version_obsoleta_se_rechaza() {
        let n = Arc::new(LocalNonces::default());
        let mut f = fsm(&n);
        assert_eq!(
            f.on_message(their_version(1, MIN_PEER_PROTO_VERSION - 1), S(1)),
            vec![Action::Disconnect(Disconnect::Obsolete(
                MIN_PEER_PROTO_VERSION - 1
            ))]
        );
        assert_eq!(f.score(), 0);
    }

    #[test]
    fn version_repetida_suma_un_punto() {
        let n = Arc::new(LocalNonces::default());
        let mut f = ready(&n);
        assert!(
            f.on_message(their_version(2, PROTOCOL_VERSION), S(5))
                .is_empty()
        );
        assert!(f.on_message(Message::Verack, S(5)).is_empty());
        assert_eq!(f.score(), 2);
        assert_eq!(f.state(), State::Ready);
    }

    #[test]
    fn apreton_vence_a_los_60_s() {
        let n = Arc::new(LocalNonces::default());
        let mut f = fsm(&n);
        assert!(f.on_tick(S(59)).is_empty());
        assert_eq!(
            f.on_tick(S(60)),
            vec![Action::Disconnect(Disconnect::HandshakeTimeout)]
        );
        // A mitad de camino (version sin verack) también vence.
        let mut f = fsm(&n);
        f.on_message(their_version(1, PROTOCOL_VERSION), S(1));
        assert_eq!(
            f.on_tick(S(60)),
            vec![Action::Disconnect(Disconnect::HandshakeTimeout)]
        );
    }

    #[test]
    fn ping_cada_2_min_y_corte_a_los_20() {
        let n = Arc::new(LocalNonces::default());
        let mut f = ready(&n);
        assert!(f.on_tick(S(100)).is_empty());
        let a = f.on_tick(S(121));
        let [Action::Send(Message::Ping(nonce))] = a.as_slice() else {
            unreachable!("{a:?}")
        };
        let nonce = *nonce;
        // Mientras espera el pong no manda otro ping.
        assert!(f.on_tick(S(121 + 300)).is_empty());
        // Un pong con otro nonce no cuenta.
        f.on_message(Message::Pong(nonce.wrapping_add(1)), S(122));
        assert!(f.latency().is_none());
        assert_eq!(
            f.on_tick(S(121 + 20 * 60)),
            vec![Action::Disconnect(Disconnect::PingTimeout)]
        );
    }

    #[test]
    fn pong_correcto_mide_latencia() {
        let n = Arc::new(LocalNonces::default());
        let mut f = ready(&n);
        let a = f.on_tick(S(121));
        let [Action::Send(Message::Ping(nonce))] = a.as_slice() else {
            unreachable!()
        };
        f.on_message(Message::Pong(*nonce), S(123));
        assert_eq!(f.latency(), Some(S(2)));
        // Respondido: no vence; a los 20 min toca otro ping, no una desconexión.
        let a = f.on_tick(S(121 + 20 * 60));
        assert!(
            matches!(a.as_slice(), [Action::Send(Message::Ping(_))]),
            "{a:?}"
        );
    }

    #[test]
    fn responde_ping_del_par() {
        let n = Arc::new(LocalNonces::default());
        let mut f = ready(&n);
        assert_eq!(
            f.on_message(Message::Ping(9), S(3)),
            vec![Action::Send(Message::Pong(9))]
        );
    }

    #[test]
    fn mal_formado_banea_y_addr_grande_suma_20() {
        let n = Arc::new(LocalNonces::default());
        let mut f = ready(&n);
        for _ in 0..4 {
            assert!(
                f.on_decode_error(Some(TAG_ADDR), &DecodeError::TooLong(1001))
                    .is_empty()
            );
        }
        assert_eq!(f.score(), 80);
        assert_eq!(
            f.on_decode_error(Some(TAG_ADDR), &DecodeError::TooLong(1001)),
            vec![Action::Ban, Action::Disconnect(Disconnect::Banned)]
        );
        let mut f = ready(&n);
        assert_eq!(
            f.on_decode_error(Some(4), &DecodeError::UnexpectedEof),
            vec![Action::Ban, Action::Disconnect(Disconnect::Banned)]
        );
    }
}
