//! Retransmisión de transacciones.
//!
//! * **Anuncio** por `inv` (wtxid) con un retraso aleatorio exponencial (Poisson) por par:
//!   media de 2 s en salientes y 5 s en entrantes. Así no se deduce el origen de una tx por
//!   quién la anunció primero. Como en Bitcoin Core, el reloj de cada par se renueva cada vez
//!   que vence, haya o no algo que anunciar: un nodo inactivo no anuncia su primera tx al
//!   instante.
//! * **Pedido** por `getdata`, respuesta con `tx` o `notfound`. Solo se acepta una tx que se
//!   pidió a ese par.
//! * **Nada** se manda a pares que pidieron `relay = false` ni por conexiones solo de bloques
//!   (`tx_relay` del evento `Ready`), y tampoco se aceptan sus anuncios.
//! * **Topes por par**: anuncios pendientes ([`RelayConfig::max_pending`]), pedidos en vuelo
//!   ([`RelayConfig::max_in_flight`]) y tasa de anuncios con cubeta de tokens. Lo que excede
//!   se descarta sin castigo.
//! * **Castigo**: una tx inválida por consenso suma 100 puntos; una que solo es no estándar o no
//!   paga lo suficiente, nada.
//! * **Huérfanas** (falta un padre): hasta 100, de ≤ 100 KB cada una, caducan en 20 min y, si
//!   no hay lugar, sale una al azar. Entran solas cuando llega el padre; no se le piden los
//!   padres al par (el `inv` es por wtxid y el padre se identifica por txid).
//! * **CPFP**: un padre rechazado solo por propina baja se guarda (mismos topes que las
//!   huérfanas); si llega un hijo que lo gasta, se prueban juntos como paquete 1+1.
//! * Las tx rechazadas se recuerdan para no volver a pedirlas hasta el próximo bloque (la tarifa
//!   base pudo bajar).
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::SocketAddr,
    time::{Duration, Instant},
};

use quantic_chainstate::Chain;
use quantic_crypto::{ids, rng};
use quantic_mempool::{Mempool, MempoolError};
use quantic_p2p::message::{InvKind, Message};
use quantic_primitives::{Encodable, Hash48, Transaction};

/// Configuración.
#[derive(Clone, Copy, Debug)]
pub struct RelayConfig {
    /// Media del retraso de anuncio a salientes.
    pub announce_outbound: Duration,
    /// Media del retraso de anuncio a entrantes.
    pub announce_inbound: Duration,
    /// Anuncios recibidos y todavía no pedidos, por par.
    pub max_pending: usize,
    /// Pedidos en vuelo por par.
    pub max_in_flight: usize,
    /// Plazo de un pedido; después se le pide a otro par que la anunció.
    pub request_timeout: Duration,
    /// Capacidad de la cubeta de anuncios por par.
    pub inv_burst: f64,
    /// Anuncios por segundo que se reponen.
    pub inv_rate: f64,
    /// wtxid que se recuerda por par como "ya la conoce".
    pub max_known: usize,
    /// Huérfanas.
    pub max_orphans: usize,
    /// Tamaño máximo de una huérfana.
    pub max_orphan_bytes: usize,
    /// Vida de una huérfana.
    pub orphan_ttl: Duration,
    /// Transacciones que se sirven por `getdata` (el resto va en `notfound`).
    pub max_serve: usize,
    /// wtxid por mensaje `inv` de anuncio.
    pub max_announce: usize,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            announce_outbound: Duration::from_secs(2),
            announce_inbound: Duration::from_secs(5),
            max_pending: 5_000,
            max_in_flight: 100,
            request_timeout: Duration::from_secs(60),
            inv_burst: 5_000.0,
            inv_rate: 100.0,
            max_known: 50_000,
            max_orphans: 100,
            max_orphan_bytes: 100_000,
            orphan_ttl: Duration::from_secs(20 * 60),
            max_serve: 1_000,
            max_announce: 1_000,
        }
    }
}

/// Lo que hay que hacer afuera.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Enviar un mensaje.
    Send(SocketAddr, Message),
    /// Sumar puntos de mal comportamiento (tx inválida por consenso).
    Misbehave(SocketAddr, String),
}

/// Conjunto acotado: al pasar el tope se olvida lo más viejo.
#[derive(Debug, Default)]
struct Bounded {
    set: HashSet<Hash48>,
    order: VecDeque<Hash48>,
}

impl Bounded {
    fn insert(&mut self, h: Hash48, cap: usize) {
        if self.set.insert(h) {
            self.order.push_back(h);
            while self.order.len() > cap {
                if let Some(old) = self.order.pop_front() {
                    self.set.remove(&old);
                }
            }
        }
    }
    fn contains(&self, h: &Hash48) -> bool {
        self.set.contains(h)
    }
    fn len(&self) -> usize {
        self.order.len()
    }
}

#[derive(Debug)]
struct Peer {
    relay: bool,
    outbound: bool,
    known: Bounded,
    queue: Vec<Hash48>,
    queued: HashSet<Hash48>,
    next_announce: Instant,
    pending: VecDeque<Hash48>,
    pending_set: HashSet<Hash48>,
    in_flight: usize,
    tokens: f64,
    refilled: Instant,
}

#[derive(Debug, Clone, Copy)]
struct Request {
    peer: SocketAddr,
    since: Instant,
}

#[derive(Debug)]
struct Orphan {
    tx: Transaction,
    wtxid: Hash48,
    from: SocketAddr,
    expires: Instant,
}

/// Estado de la retransmisión.
#[derive(Debug)]
pub struct TxRelay {
    cfg: RelayConfig,
    peers: HashMap<SocketAddr, Peer>,
    requested: HashMap<Hash48, Request>,
    orphans: HashMap<Hash48, Orphan>,
    low_tip: HashMap<Hash48, (Transaction, Instant)>,
    rejects: Bounded,
}

/// Número aleatorio en [0, 1).
fn unit() -> f64 {
    let b = rng::array::<8>().unwrap_or([0x80; 8]);
    (u64::from_le_bytes(b) >> 11) as f64 / (1u64 << 53) as f64
}

/// Retraso exponencial de media `mean`, topado en 10 veces la media.
fn poisson(mean: Duration) -> Duration {
    let x = -(1.0 - unit()).ln();
    mean.mul_f64(x.min(10.0))
}

impl TxRelay {
    /// Nuevo.
    pub fn new(cfg: RelayConfig) -> Self {
        Self {
            cfg,
            peers: HashMap::new(),
            requested: HashMap::new(),
            orphans: HashMap::new(),
            low_tip: HashMap::new(),
            rejects: Bounded::default(),
        }
    }

    /// Huérfanas guardadas.
    pub fn orphans(&self) -> usize {
        self.orphans.len()
    }

    /// Anuncios pendientes de un par (para pruebas y diagnóstico).
    pub fn pending(&self, addr: &SocketAddr) -> usize {
        self.peers.get(addr).map_or(0, |p| p.pending.len())
    }

    /// wtxid recordados de un par.
    pub fn known(&self, addr: &SocketAddr) -> usize {
        self.peers.get(addr).map_or(0, |p| p.known.len())
    }

    /// Pedidos en vuelo en total.
    pub fn in_flight(&self) -> usize {
        self.requested.len()
    }

    /// Par listo. `tx_relay` falso: ni se le manda ni se le acepta nada.
    pub fn on_ready(&mut self, addr: SocketAddr, outbound: bool, tx_relay: bool, now: Instant) {
        let mean = if outbound {
            self.cfg.announce_outbound
        } else {
            self.cfg.announce_inbound
        };
        self.peers.insert(
            addr,
            Peer {
                relay: tx_relay,
                outbound,
                known: Bounded::default(),
                queue: Vec::new(),
                queued: HashSet::new(),
                next_announce: now + poisson(mean),
                pending: VecDeque::new(),
                pending_set: HashSet::new(),
                in_flight: 0,
                tokens: self.cfg.inv_burst,
                refilled: now,
            },
        );
    }

    /// Par desconectado: sus pedidos quedan libres para otros.
    pub fn on_disconnect(&mut self, addr: SocketAddr) {
        self.peers.remove(&addr);
        self.requested.retain(|_, r| r.peer != addr);
    }

    /// `inv` con transacciones.
    pub fn on_inv(
        &mut self,
        addr: SocketAddr,
        items: &[(InvKind, Hash48)],
        mp: &Mempool,
        now: Instant,
    ) -> Vec<Action> {
        let cfg = self.cfg;
        let Some(p) = self.peers.get_mut(&addr) else {
            return Vec::new();
        };
        if !p.relay {
            return Vec::new();
        }
        let secs = now.duration_since(p.refilled).as_secs_f64();
        p.tokens = (p.tokens + secs * cfg.inv_rate).min(cfg.inv_burst);
        p.refilled = now;
        for (k, w) in items {
            if *k != InvKind::Tx {
                continue;
            }
            if p.tokens < 1.0 {
                break;
            }
            p.tokens -= 1.0;
            p.known.insert(*w, cfg.max_known);
            // Lo que otro par ya está trayendo queda pendiente aquí, por si ese no responde.
            if mp.contains_wtxid(w)
                || self.rejects.contains(w)
                || self.orphans.values().any(|o| o.wtxid == *w)
                || p.pending.len() >= cfg.max_pending
                || p.pending_set.contains(w)
            {
                continue;
            }
            p.pending_set.insert(*w);
            p.pending.push_back(*w);
        }
        self.request(addr, mp, now)
    }

    /// Pide a `addr` lo que anunció y nadie está trayendo.
    fn request(&mut self, addr: SocketAddr, mp: &Mempool, now: Instant) -> Vec<Action> {
        let max = self.cfg.max_in_flight;
        let Some(p) = self.peers.get_mut(&addr) else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        let mut keep = VecDeque::new();
        while p.in_flight < max {
            let Some(w) = p.pending.pop_front() else {
                break;
            };
            if mp.contains_wtxid(&w) || self.rejects.contains(&w) {
                p.pending_set.remove(&w);
                continue;
            }
            if self.requested.contains_key(&w) {
                // Otro par la está trayendo; queda por si ese falla.
                keep.push_back(w);
                continue;
            }
            p.pending_set.remove(&w);
            self.requested.insert(
                w,
                Request {
                    peer: addr,
                    since: now,
                },
            );
            p.in_flight += 1;
            ids.push((InvKind::Tx, w));
        }
        // Lo que esperaba a otro par vuelve al frente, en orden.
        while let Some(w) = keep.pop_back() {
            p.pending.push_front(w);
        }
        if ids.is_empty() {
            Vec::new()
        } else {
            vec![Action::Send(addr, Message::GetData(ids))]
        }
    }

    /// `getdata` de transacciones.
    pub fn on_getdata(
        &mut self,
        addr: SocketAddr,
        items: &[(InvKind, Hash48)],
        mp: &Mempool,
    ) -> Vec<Action> {
        let cfg = self.cfg;
        let Some(p) = self.peers.get_mut(&addr) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut missing = Vec::new();
        let mut served = 0;
        for (k, w) in items {
            if *k != InvKind::Tx {
                continue;
            }
            match mp.get_by_wtxid(w) {
                Some(e) if p.relay && served < cfg.max_serve => {
                    served += 1;
                    p.known.insert(*w, cfg.max_known);
                    out.push(Action::Send(addr, Message::Tx(Box::new(e.tx.clone()))));
                }
                _ => missing.push((InvKind::Tx, *w)),
            }
        }
        if !missing.is_empty() {
            out.push(Action::Send(addr, Message::NotFound(missing)));
        }
        out
    }

    /// `notfound` de transacciones: el pedido queda libre para otro par.
    pub fn on_notfound(&mut self, addr: SocketAddr, items: &[(InvKind, Hash48)]) {
        for (k, w) in items {
            if *k == InvKind::Tx && self.requested.get(w).is_some_and(|r| r.peer == addr) {
                self.requested.remove(w);
                if let Some(p) = self.peers.get_mut(&addr) {
                    p.in_flight = p.in_flight.saturating_sub(1);
                }
            }
        }
    }

    /// Una transacción de un par.
    pub fn on_tx(
        &mut self,
        addr: SocketAddr,
        tx: Transaction,
        chain: &Chain,
        mp: &mut Mempool,
        now: Instant,
    ) -> Vec<Action> {
        let w = ids::wtxid(&tx);
        // Solo lo que se le pidió a este par.
        if !self.requested.get(&w).is_some_and(|r| r.peer == addr) {
            return Vec::new();
        }
        self.requested.remove(&w);
        let cfg = self.cfg;
        if let Some(p) = self.peers.get_mut(&addr) {
            p.in_flight = p.in_flight.saturating_sub(1);
            p.known.insert(w, cfg.max_known);
        }
        self.try_accept(tx, Some(addr), chain, mp, now)
    }

    /// Acepta `tx` y, si entra, las huérfanas que esperaban por ella.
    fn try_accept(
        &mut self,
        tx: Transaction,
        from: Option<SocketAddr>,
        chain: &Chain,
        mp: &mut Mempool,
        now: Instant,
    ) -> Vec<Action> {
        let mut out = Vec::new();
        let ctx = crate::pool::accept_ctx(chain);
        let mut work = vec![(tx, from)];
        while let Some((tx, from)) = work.pop() {
            let w = ids::wtxid(&tx);
            let mut res = mp.accept(tx.clone(), chain.state(), &ctx);
            // CPFP 1+1: el padre se rechazó por propina baja (o por no pagar la base) y llega un
            // hijo que lo paga.
            if res == Err(MempoolError::MissingInput)
                && let Some(pid) = tx
                    .inputs
                    .iter()
                    .map(|i| i.prevout.txid)
                    .find(|t| self.low_tip.contains_key(t))
                && let Some((parent, _)) = self.low_tip.remove(&pid)
            {
                let pw = ids::wtxid(&parent);
                res = mp
                    .accept_package(parent, tx.clone(), chain.state(), &ctx)
                    .map(|(_, cid)| {
                        self.announce(pw, None);
                        cid
                    });
            }
            match res {
                Ok(txid) => {
                    self.announce(w, from);
                    let ready: Vec<Hash48> = self
                        .orphans
                        .iter()
                        .filter(|(_, o)| o.tx.inputs.iter().any(|i| i.prevout.txid == txid))
                        .map(|(k, _)| *k)
                        .collect();
                    for k in ready {
                        if let Some(o) = self.orphans.remove(&k) {
                            work.push((o.tx, Some(o.from)));
                        }
                    }
                }
                Err(MempoolError::MissingInput) => {
                    if let Some(a) = from {
                        self.add_orphan(tx, w, a, now);
                    }
                }
                Err(MempoolError::Duplicate) => {}
                // Propina baja o, desde L2-4, tarifa por debajo de la base: válida en consenso si
                // un hijo la paga. Se guarda por si llega ese hijo.
                Err(MempoolError::LowTip | MempoolError::LowFee) => {
                    self.rejects.insert(w, self.cfg.max_known);
                    if from.is_some() {
                        // El hijo pudo llegar antes (quedó huérfano): se vuelve a probar y,
                        // al no encontrar la entrada, toma a este padre como paquete.
                        let txid = ids::txid(&tx);
                        let waiting: Vec<Hash48> = self
                            .orphans
                            .iter()
                            .filter(|(_, o)| o.tx.inputs.iter().any(|i| i.prevout.txid == txid))
                            .map(|(k, _)| *k)
                            .collect();
                        self.add_low_tip(tx, now);
                        for k in waiting {
                            if let Some(o) = self.orphans.remove(&k) {
                                work.push((o.tx, Some(o.from)));
                            }
                        }
                    }
                }
                Err(e) => {
                    self.rejects.insert(w, self.cfg.max_known);
                    if e.is_consensus_invalid()
                        && let Some(a) = from
                    {
                        out.push(Action::Misbehave(a, format!("tx inválida: {e}")));
                    }
                }
            }
        }
        out
    }

    /// Guarda un padre de propina baja o por debajo de la base por si llega un hijo que lo
    /// pague (mismos topes que las huérfanas).
    fn add_low_tip(&mut self, tx: Transaction, now: Instant) {
        if tx.to_bytes().len() > self.cfg.max_orphan_bytes {
            return;
        }
        if self.low_tip.len() >= self.cfg.max_orphans {
            let n = self.low_tip.len();
            let pick = (unit() * n as f64) as usize % n.max(1);
            if let Some(k) = self.low_tip.keys().nth(pick).copied() {
                self.low_tip.remove(&k);
            }
        }
        self.low_tip
            .insert(ids::txid(&tx), (tx, now + self.cfg.orphan_ttl));
    }

    fn add_orphan(&mut self, tx: Transaction, wtxid: Hash48, from: SocketAddr, now: Instant) {
        if tx.to_bytes().len() > self.cfg.max_orphan_bytes {
            return;
        }
        let txid = ids::txid(&tx);
        if self.orphans.contains_key(&txid) {
            return;
        }
        if self.orphans.len() >= self.cfg.max_orphans {
            let n = self.orphans.len();
            let pick = (unit() * n as f64) as usize % n.max(1);
            if let Some(k) = self.orphans.keys().nth(pick).copied() {
                self.orphans.remove(&k);
            }
        }
        self.orphans.insert(
            txid,
            Orphan {
                tx,
                wtxid,
                from,
                expires: now + self.cfg.orphan_ttl,
            },
        );
    }

    /// Cambió la punta: se olvidan los rechazos (una tx que no pagaba la base puede pagarla
    /// ahora).
    pub fn new_tip(&mut self) {
        self.rejects = Bounded::default();
    }

    /// Transacción propia (`sendrawtransaction`) ya aceptada en la mempool: se anuncia a todos.
    pub fn local(&mut self, wtxid: Hash48) {
        self.announce(wtxid, None);
    }

    fn announce(&mut self, w: Hash48, except: Option<SocketAddr>) {
        for (a, p) in &mut self.peers {
            if p.relay && Some(*a) != except && !p.known.contains(&w) && p.queued.insert(w) {
                p.queue.push(w);
            }
        }
    }

    /// Revisión periódica: pedidos vencidos, anuncios que tocan, huérfanas viejas.
    pub fn tick(&mut self, mp: &Mempool, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        let timeout = self.cfg.request_timeout;
        let expired: Vec<(Hash48, SocketAddr)> = self
            .requested
            .iter()
            .filter(|(_, r)| now.duration_since(r.since) > timeout)
            .map(|(w, r)| (*w, r.peer))
            .collect();
        for (w, a) in expired {
            self.requested.remove(&w);
            if let Some(p) = self.peers.get_mut(&a) {
                p.in_flight = p.in_flight.saturating_sub(1);
            }
        }
        let addrs: Vec<SocketAddr> = self.peers.keys().copied().collect();
        for a in addrs {
            out.extend(self.request(a, mp, now));
        }
        let cfg = self.cfg;
        for (a, p) in &mut self.peers {
            if now < p.next_announce {
                continue;
            }
            let mean = if p.outbound {
                cfg.announce_outbound
            } else {
                cfg.announce_inbound
            };
            p.next_announce = now + poisson(mean);
            if p.queue.is_empty() {
                continue;
            }
            let take = p.queue.len().min(cfg.max_announce);
            let batch: Vec<Hash48> = p.queue.drain(..take).collect();
            let mut items = Vec::new();
            for w in batch {
                p.queued.remove(&w);
                if mp.contains_wtxid(&w) && !p.known.contains(&w) {
                    p.known.insert(w, cfg.max_known);
                    items.push((InvKind::Tx, w));
                }
            }
            if !items.is_empty() {
                out.push(Action::Send(*a, Message::Inv(items)));
            }
        }
        self.orphans.retain(|_, o| o.expires > now);
        self.low_tip.retain(|_, (_, exp)| *exp > now);
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn addr(n: u16) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 20_000 + n))
    }

    fn w(n: u32) -> Hash48 {
        let mut h = [0u8; 48];
        h[..4].copy_from_slice(&n.to_le_bytes());
        Hash48(h)
    }

    fn inv(range: std::ops::Range<u32>) -> Vec<(InvKind, Hash48)> {
        range.map(|i| (InvKind::Tx, w(i))).collect()
    }

    fn getdata_count(acts: &[Action]) -> usize {
        acts.iter()
            .map(|a| match a {
                Action::Send(_, Message::GetData(v)) => v.len(),
                _ => 0,
            })
            .sum()
    }

    #[test]
    fn inundacion_de_anuncios_queda_topada() {
        let mp = Mempool::default();
        let mut r = TxRelay::new(RelayConfig::default());
        let t = Instant::now();
        r.on_ready(addr(1), false, true, t);
        // 100.000 anuncios en dos mensajes (el tope de `inv` es 50.000).
        let a = r.on_inv(addr(1), &inv(0..50_000), &mp, t);
        let b = r.on_inv(addr(1), &inv(50_000..100_000), &mp, t);
        let cfg = RelayConfig::default();
        // En vuelo ≤ 100, pendientes ≤ 5.000, recordados ≤ cubeta (5.000).
        assert_eq!(getdata_count(&a) + getdata_count(&b), cfg.max_in_flight);
        assert!(r.pending(&addr(1)) <= cfg.max_pending);
        assert!(r.known(&addr(1)) <= cfg.inv_burst as usize);
        assert_eq!(r.in_flight(), cfg.max_in_flight);
    }

    #[test]
    fn la_cubeta_se_repone_con_el_tiempo() {
        let mp = Mempool::default();
        let cfg = RelayConfig {
            inv_burst: 10.0,
            inv_rate: 5.0,
            ..RelayConfig::default()
        };
        let mut r = TxRelay::new(cfg);
        let t = Instant::now();
        r.on_ready(addr(1), false, true, t);
        r.on_inv(addr(1), &inv(0..100), &mp, t);
        assert_eq!(r.known(&addr(1)), 10);
        r.on_inv(addr(1), &inv(100..200), &mp, t + Duration::from_secs(2));
        assert_eq!(r.known(&addr(1)), 20, "2 s · 5/s = 10 más");
    }

    #[test]
    fn sin_relay_no_se_pide_ni_se_anuncia() {
        let mp = Mempool::default();
        let mut r = TxRelay::new(RelayConfig::default());
        let t = Instant::now();
        r.on_ready(addr(1), true, false, t);
        assert!(r.on_inv(addr(1), &inv(0..10), &mp, t).is_empty());
        r.local(w(1));
        assert!(r.tick(&mp, t + Duration::from_secs(60)).is_empty());
        let gd = r.on_getdata(addr(1), &inv(0..1), &mp);
        assert!(matches!(
            gd.as_slice(),
            [Action::Send(_, Message::NotFound(_))]
        ));
    }

    #[test]
    fn un_mismo_wtxid_se_pide_a_un_solo_par_y_vence() {
        let mp = Mempool::default();
        let cfg = RelayConfig::default();
        let mut r = TxRelay::new(cfg);
        let t = Instant::now();
        r.on_ready(addr(1), true, true, t);
        r.on_ready(addr(2), true, true, t);
        assert_eq!(getdata_count(&r.on_inv(addr(1), &inv(0..1), &mp, t)), 1);
        assert_eq!(getdata_count(&r.on_inv(addr(2), &inv(0..1), &mp, t)), 0);
        // El primero no responde: vence y se le pide al segundo.
        let later = t + cfg.request_timeout + Duration::from_secs(1);
        let acts = r.tick(&mp, later);
        assert!(acts.contains(&Action::Send(
            addr(2),
            Message::GetData(vec![(InvKind::Tx, w(0))])
        )));
    }

    fn chain() -> Chain {
        Chain::open(
            std::sync::Arc::new(quantic_storage::MemoryStore::default()),
            quantic_consensus::ChainParams::regtest(),
        )
        .unwrap()
    }

    /// Tx cuyo padre no existe, con `pad` bytes de testigo para controlar el tamaño.
    fn orphan_tx(n: u32, pad: usize) -> Transaction {
        use quantic_primitives::{Amount, OutPoint, TxIn, TxOut, Witness};
        Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: w(n),
                    vout: 0,
                },
                sequence: u32::MAX,
                witness: Witness(vec![vec![0; pad]]),
            }],
            outputs: vec![TxOut::pay(Amount(1), Hash48([1; 48]))],
            lock_time: 0,
            extensions: Vec::new(),
        }
    }

    /// Anuncia `tx` desde `a` y la entrega.
    fn deliver(
        r: &mut TxRelay,
        a: SocketAddr,
        tx: Transaction,
        c: &Chain,
        mp: &mut Mempool,
        t: Instant,
    ) {
        let wt = ids::wtxid(&tx);
        r.on_inv(a, &[(InvKind::Tx, wt)], mp, t);
        r.on_tx(a, tx, c, mp, t);
    }

    #[test]
    fn tx_no_pedida_se_ignora() {
        let c = chain();
        let mut mp = Mempool::default();
        let mut r = TxRelay::new(RelayConfig::default());
        let t = Instant::now();
        r.on_ready(addr(1), true, true, t);
        assert!(r.on_tx(addr(1), orphan_tx(1, 0), &c, &mut mp, t).is_empty());
        assert_eq!(r.orphans(), 0, "ni se valida ni se guarda");
    }

    #[test]
    fn huerfanas_topadas_por_cantidad_tamano_y_tiempo() {
        let c = chain();
        let mut mp = Mempool::default();
        let cfg = RelayConfig::default();
        let mut r = TxRelay::new(cfg);
        let t = Instant::now();
        r.on_ready(addr(1), true, true, t);
        for i in 0..150 {
            deliver(&mut r, addr(1), orphan_tx(i, 0), &c, &mut mp, t);
        }
        assert_eq!(r.orphans(), cfg.max_orphans, "sale una al azar al llenarse");
        let big = orphan_tx(1_000, cfg.max_orphan_bytes);
        let before = r.orphans();
        deliver(&mut r, addr(1), big, &c, &mut mp, t);
        assert_eq!(r.orphans(), before, "una de más de 100 KB no entra");
        r.tick(&mp, t + cfg.orphan_ttl + Duration::from_secs(1));
        assert_eq!(r.orphans(), 0, "caducan a los 20 min");
    }

    #[test]
    fn retraso_de_anuncio_exponencial() {
        let n = 2_000;
        let mean = Duration::from_secs(2);
        let total: f64 = (0..n).map(|_| poisson(mean).as_secs_f64()).sum();
        let avg = total / n as f64;
        assert!((1.6..2.4).contains(&avg), "media {avg}");
        assert!((0..n).all(|_| poisson(mean) <= mean * 10));
    }
}
