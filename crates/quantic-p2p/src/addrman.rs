//! Libreta de direcciones al estilo de Bitcoin Core, con defensas contra eclipse.
//!
//! * Tabla **new** (direcciones oídas): 1.024 cubetas × 64. Tabla **tried** (direcciones a las
//!   que ya nos conectamos): 256 cubetas × 64.
//! * La cubeta se elige con un hash con llave secreta por nodo (`key`, 32 B aleatorios), así un
//!   atacante no puede calcular dónde caerán sus direcciones.
//! * La cubeta de *new* depende del grupo de red de la dirección **y** del grupo de quien la
//!   anunció: un mismo origen /16 alcanza como máximo [`NEW_BUCKETS_PER_SOURCE_GROUP`] cubetas
//!   (de 1.024), por más direcciones que mande.
//! * Cuando una cubeta de *tried* choca, se prueba la dirección vieja antes de expulsarla
//!   (*test-before-evict*).
//! * Persistencia en `peers.dat` (versión, suma de control, escritura atómica).
use std::{
    collections::{BTreeSet, HashMap},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
};

use quantic_crypto::hash::tagged;
use quantic_primitives::{
    Decodable, DecodeError, Encodable,
    encode::{Reader, write_varint},
};
use tracing::warn;

use crate::{MAX_ADDR, banman::canonical_ip, message::AddrEntry, store};

/// Cubetas de la tabla *new*.
pub const NEW_BUCKETS: usize = 1024;
/// Cubetas de la tabla *tried*.
pub const TRIED_BUCKETS: usize = 256;
/// Posiciones por cubeta.
pub const BUCKET_SIZE: usize = 64;
/// Cubetas de *new* que puede alcanzar un mismo grupo de origen.
pub const NEW_BUCKETS_PER_SOURCE_GROUP: u64 = 64;
/// Cubetas de *tried* que puede alcanzar un mismo grupo de red.
pub const TRIED_BUCKETS_PER_GROUP: u64 = 8;
/// Porcentaje máximo de la libreta que se entrega en una respuesta a `getaddr`.
pub const GETADDR_MAX_PCT: usize = 23;
/// Una dirección con fecha más de 10 min en el futuro se descarta.
pub const MAX_FUTURE_SECS: u64 = 10 * 60;
/// Ventana del *test-before-evict*: 4 h.
const REPLACEMENT_SECS: u64 = 4 * 3600;
/// Una colisión sin resolver en 40 min se resuelve a favor de la nueva.
const COLLISION_TIMEOUT_SECS: u64 = 40 * 60;

const FILE_MAGIC: [u8; 4] = *b"QPEE";
const FILE_VERSION: u8 = 1;
/// Tope de entradas al cargar `peers.dat`.
const MAX_FILE_ENTRIES: u64 = ((NEW_BUCKETS + TRIED_BUCKETS) * BUCKET_SIZE) as u64;

/// Grupo de red (/16 en IPv4, /32 en IPv6). IPv4 mapeada cuenta como IPv4.
pub fn net_group(a: &SocketAddr) -> Vec<u8> {
    ip_group(a.ip())
}

/// Grupo de red de una IP. Un origen interno (semilla DNS) es su propio grupo.
pub fn ip_group(ip: IpAddr) -> Vec<u8> {
    if crate::bootstrap::is_internal(ip)
        && let IpAddr::V6(v) = ip
    {
        let mut g = vec![7];
        g.extend_from_slice(&v.octets()[6..]);
        return g;
    }
    match canonical_ip(ip) {
        IpAddr::V4(v) => {
            let o = v.octets();
            vec![4, o[0], o[1]]
        }
        IpAddr::V6(v) => {
            let o = v.octets();
            vec![6, o[0], o[1], o[2], o[3]]
        }
    }
}

/// ¿Es una dirección alcanzable en Internet? (excluye privadas, locales, de documentación,
/// multidifusión y reservadas).
pub fn is_routable(a: &SocketAddr) -> bool {
    if a.port() == 0 {
        return false;
    }
    match canonical_ip(a.ip()) {
        IpAddr::V4(v) => routable_v4(v),
        IpAddr::V6(v) => routable_v6(v),
    }
}

fn routable_v4(v: Ipv4Addr) -> bool {
    let o = v.octets();
    !(v.is_unspecified()
        || v.is_loopback()
        || v.is_private()
        || v.is_link_local()
        || v.is_broadcast()
        || v.is_multicast()
        || v.is_documentation()
        || o[0] == 0
        || o[0] >= 240
        || (o[0] == 100 && (64..128).contains(&o[1])) // RFC 6598
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19))) // RFC 2544
}

fn routable_v6(v: Ipv6Addr) -> bool {
    let s = v.segments();
    !(v.is_unspecified()
        || v.is_loopback()
        || v.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00 // RFC 4193, única local
        || (s[0] & 0xffc0) == 0xfe80 // enlace local
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentación
        || (s[0] == 0x2001 && (s[1] & 0xfff0) == 0x0010)) // RFC 4843 ORCHID
}

fn addr_key(a: &SocketAddr) -> Vec<u8> {
    let v6 = match canonical_ip(a.ip()) {
        IpAddr::V4(v) => v.to_ipv6_mapped(),
        IpAddr::V6(v) => v,
    };
    let mut k = v6.octets().to_vec();
    k.extend_from_slice(&a.port().to_le_bytes());
    k
}

/// Una entrada de la libreta.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddrInfo {
    /// Dirección.
    pub addr: SocketAddr,
    /// IP de quien nos la anunció.
    pub source: IpAddr,
    /// Servicios.
    pub services: u64,
    /// Última vez vista activa (segundos Unix).
    pub time: u64,
    /// Último intento de conexión.
    pub last_try: u64,
    /// Última conexión exitosa.
    pub last_success: u64,
    /// Intentos fallidos desde el último éxito.
    pub attempts: u32,
    /// ¿Está en *tried*?
    pub in_tried: bool,
}

impl AddrInfo {
    /// Una dirección que ya no vale la pena: vieja, del futuro, o que falla seguido.
    pub fn is_terrible(&self, now: u64) -> bool {
        if self.last_try != 0 && now.saturating_sub(self.last_try) < 60 {
            return false; // se acaba de probar: se le da un minuto
        }
        self.time > now.saturating_add(MAX_FUTURE_SECS)
            || self.time == 0
            || now.saturating_sub(self.time) > 30 * 24 * 3600
            || (self.last_success == 0 && self.attempts >= 3)
            || (now.saturating_sub(self.last_success) > 7 * 24 * 3600 && self.attempts >= 10)
    }

    /// Probabilidad relativa de elegirla (Bitcoin Core: 0,66^intentos; 1 % si se probó hace
    /// menos de 10 min).
    fn chance(&self, now: u64) -> f64 {
        let mut c = 1.0;
        if now.saturating_sub(self.last_try) < 10 * 60 {
            c *= 0.01;
        }
        c * 0.66f64.powi(self.attempts.min(8) as i32)
    }
}

/// Número aleatorio (cripto).
pub fn rand_u64() -> u64 {
    quantic_crypto::rng::array::<8>().map_or(0, u64::from_le_bytes)
}

fn rand_below(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        (rand_u64() % n as u64) as usize
    }
}

/// Libreta de direcciones.
pub struct AddrMan {
    key: [u8; 32],
    entries: HashMap<u64, AddrInfo>,
    by_addr: HashMap<SocketAddr, u64>,
    new_table: Vec<Option<u64>>,
    tried_table: Vec<Option<u64>>,
    next_id: u64,
    n_new: usize,
    n_tried: usize,
    /// Direcciones que quieren entrar a *tried* y chocaron (se prueba la vieja primero).
    collisions: BTreeSet<u64>,
    /// ¿Se aceptan direcciones no enrutables? (solo regtest).
    allow_local: bool,
}

impl AddrMan {
    /// Libreta vacía con llave aleatoria.
    pub fn new(allow_local: bool) -> Self {
        let key = quantic_crypto::rng::array::<32>().unwrap_or_else(|_| {
            // Sin RNG del sistema no hay forma segura de seguir: llave derivada del reloj.
            *tagged(
                "quantic/addrman-key",
                &[&super::peer::unix_now().to_le_bytes()],
            )
            .0
            .first_chunk::<32>()
            .unwrap_or(&[0; 32])
        });
        Self::with_key(key, allow_local)
    }

    /// Libreta vacía con una llave dada (pruebas).
    pub fn with_key(key: [u8; 32], allow_local: bool) -> Self {
        Self {
            key,
            entries: HashMap::new(),
            by_addr: HashMap::new(),
            new_table: vec![None; NEW_BUCKETS * BUCKET_SIZE],
            tried_table: vec![None; TRIED_BUCKETS * BUCKET_SIZE],
            next_id: 0,
            n_new: 0,
            n_tried: 0,
            collisions: BTreeSet::new(),
            allow_local,
        }
    }

    fn h(&self, tag: &str, parts: &[&[u8]]) -> u64 {
        let mut all: Vec<&[u8]> = Vec::with_capacity(parts.len() + 1);
        all.push(&self.key);
        all.extend_from_slice(parts);
        let d = tagged(tag, &all);
        u64::from_le_bytes(*d.0.first_chunk::<8>().unwrap_or(&[0; 8]))
    }

    /// Grupo usado para repartir en cubetas. En regtest (`allow_local`) todos los nodos están en
    /// 127.0.0.1: con el grupo /16 caerían todos en la misma cubeta y chocarían entre sí, así
    /// que ahí se usa la dirección completa (IP y puerto). Mainnet y testnet usan el /16.
    fn bucket_group(&self, addr: &SocketAddr) -> Vec<u8> {
        if self.allow_local {
            addr_key(addr)
        } else {
            net_group(addr)
        }
    }

    /// Cubeta de *new* para `addr` anunciada por `source`.
    pub fn new_bucket(&self, addr: &SocketAddr, source: IpAddr) -> usize {
        if self.allow_local {
            // Regtest: todo llega de 127.0.0.1; el tope por origen (defensa anti-eclipse) solo
            // haría chocar a los nodos de prueba entre sí.
            return (self.h("addrman/new-local", &[&addr_key(addr)]) % NEW_BUCKETS as u64) as usize;
        }
        let src = ip_group(source);
        let h1 = self.h("addrman/new1", &[&self.bucket_group(addr), &src])
            % NEW_BUCKETS_PER_SOURCE_GROUP;
        (self.h("addrman/new2", &[&src, &h1.to_le_bytes()]) % NEW_BUCKETS as u64) as usize
    }

    /// Cubeta de *tried* para `addr`.
    pub fn tried_bucket(&self, addr: &SocketAddr) -> usize {
        let h1 = self.h("addrman/tried1", &[&addr_key(addr)]) % TRIED_BUCKETS_PER_GROUP;
        (self.h(
            "addrman/tried2",
            &[&self.bucket_group(addr), &h1.to_le_bytes()],
        ) % TRIED_BUCKETS as u64) as usize
    }

    fn position(&self, tried: bool, bucket: usize, addr: &SocketAddr) -> usize {
        let tag = if tried {
            "addrman/pos-t"
        } else {
            "addrman/pos-n"
        };
        (self.h(tag, &[&(bucket as u64).to_le_bytes(), &addr_key(addr)]) % BUCKET_SIZE as u64)
            as usize
    }

    fn new_slot(&self, addr: &SocketAddr, source: IpAddr) -> usize {
        let b = self.new_bucket(addr, source);
        b * BUCKET_SIZE + self.position(false, b, addr)
    }

    fn tried_slot(&self, addr: &SocketAddr) -> usize {
        let b = self.tried_bucket(addr);
        b * BUCKET_SIZE + self.position(true, b, addr)
    }

    /// Direcciones en *new*.
    pub fn size_new(&self) -> usize {
        self.n_new
    }
    /// Direcciones en *tried*.
    pub fn size_tried(&self) -> usize {
        self.n_tried
    }
    /// Total.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// ¿Vacía?
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// Entrada de una dirección.
    pub fn get(&self, a: &SocketAddr) -> Option<&AddrInfo> {
        self.by_addr.get(a).and_then(|id| self.entries.get(id))
    }

    /// ¿Se puede guardar esta dirección?
    pub fn acceptable(&self, a: &SocketAddr) -> bool {
        a.port() != 0 && (self.allow_local || is_routable(a))
    }

    fn remove_id(&mut self, id: u64) {
        if let Some(info) = self.entries.remove(&id) {
            self.by_addr.remove(&info.addr);
            self.collisions.remove(&id);
            if info.in_tried {
                self.n_tried -= 1;
            } else {
                self.n_new -= 1;
            }
        }
    }

    /// Agrega direcciones anunciadas por `source`. Devuelve cuántas son nuevas.
    pub fn add(&mut self, list: &[AddrEntry], source: IpAddr, now: u64) -> usize {
        let mut added = 0;
        for e in list.iter().take(MAX_ADDR) {
            let addr = SocketAddr::new(canonical_ip(e.addr.ip()), e.addr.port());
            if !self.acceptable(&addr) || e.time > now.saturating_add(MAX_FUTURE_SECS) {
                continue;
            }
            if let Some(id) = self.by_addr.get(&addr).copied() {
                if let Some(info) = self.entries.get_mut(&id) {
                    info.time = info.time.max(e.time.min(now));
                    info.services |= e.services;
                }
                continue;
            }
            let slot = self.new_slot(&addr, source);
            if let Some(old) = self.new_table.get(slot).copied().flatten() {
                // Ocupada: solo se reemplaza una entrada inservible.
                let terrible = self.entries.get(&old).is_none_or(|i| i.is_terrible(now));
                if !terrible {
                    continue;
                }
                self.remove_id(old);
            }
            let id = self.next_id;
            self.next_id += 1;
            self.entries.insert(
                id,
                AddrInfo {
                    addr,
                    source: canonical_ip(source),
                    services: e.services,
                    time: e.time.min(now),
                    last_try: 0,
                    last_success: 0,
                    attempts: 0,
                    in_tried: false,
                },
            );
            self.by_addr.insert(addr, id);
            if let Some(s) = self.new_table.get_mut(slot) {
                *s = Some(id);
            }
            self.n_new += 1;
            added += 1;
        }
        added
    }

    /// Intento de conexión (exitoso o no) a `a`.
    pub fn attempt(&mut self, a: &SocketAddr, count_failure: bool, now: u64) {
        if let Some(info) = self.by_addr.get(a).and_then(|id| self.entries.get_mut(id)) {
            info.last_try = now;
            if count_failure {
                info.attempts = info.attempts.saturating_add(1);
            }
        }
    }

    /// Conexión exitosa a `a`: pasa a *tried* (o queda en colisión si su lugar está ocupado).
    pub fn good(&mut self, a: &SocketAddr, now: u64) {
        let Some(id) = self.by_addr.get(a).copied() else {
            return;
        };
        let Some(info) = self.entries.get_mut(&id) else {
            return;
        };
        info.last_success = now;
        info.last_try = now;
        info.time = now;
        info.attempts = 0;
        if info.in_tried {
            return;
        }
        let addr = info.addr;
        let source = info.source;
        let tslot = self.tried_slot(&addr);
        if let Some(old) = self.tried_table.get(tslot).copied().flatten()
            && old != id
        {
            // Test-before-evict: se anota y se prueba la vieja antes de sacarla.
            self.collisions.insert(id);
            return;
        }
        self.move_to_tried(id, &addr, source, tslot);
    }

    fn move_to_tried(&mut self, id: u64, addr: &SocketAddr, source: IpAddr, tslot: usize) {
        let nslot = self.new_slot(addr, source);
        if self.new_table.get(nslot).copied().flatten() == Some(id)
            && let Some(s) = self.new_table.get_mut(nslot)
        {
            *s = None;
        }
        if let Some(s) = self.tried_table.get_mut(tslot) {
            *s = Some(id);
        }
        if let Some(info) = self.entries.get_mut(&id) {
            info.in_tried = true;
        }
        self.n_new -= 1;
        self.n_tried += 1;
        self.collisions.remove(&id);
    }

    /// Para la siguiente conexión de prueba: la dirección vieja de *tried* que choca con una
    /// colisión pendiente.
    pub fn select_tried_collision(&self) -> Option<SocketAddr> {
        let id = *self.collisions.iter().next()?;
        let addr = self.entries.get(&id)?.addr;
        let old = self
            .tried_table
            .get(self.tried_slot(&addr))
            .copied()
            .flatten()?;
        Some(self.entries.get(&old)?.addr)
    }

    /// Resuelve colisiones: si la vieja respondió hace poco se queda; si no respondió (o
    /// pasaron 40 min), entra la nueva.
    pub fn resolve_collisions(&mut self, now: u64) {
        let pending: Vec<u64> = self.collisions.iter().copied().collect();
        for id in pending {
            let Some(info) = self.entries.get(&id).cloned() else {
                self.collisions.remove(&id);
                continue;
            };
            let tslot = self.tried_slot(&info.addr);
            let old = self.tried_table.get(tslot).copied().flatten();
            let Some(old_info) = old.and_then(|o| self.entries.get(&o)).cloned() else {
                // El lugar se liberó.
                self.move_to_tried(id, &info.addr, info.source, tslot);
                continue;
            };
            let recent = |t: u64| now.saturating_sub(t) < REPLACEMENT_SECS;
            if recent(old_info.last_success) {
                // La vieja está viva: la nueva sigue en *new*.
                self.collisions.remove(&id);
            } else if (recent(old_info.last_try) && old_info.attempts > 0)
                || now.saturating_sub(info.last_success) > COLLISION_TIMEOUT_SECS
            {
                // La vieja no respondió a la prueba (o la prueba nunca llegó): se reemplaza.
                if let Some(old_id) = old {
                    self.evict_from_tried(old_id, now);
                }
                self.move_to_tried(id, &info.addr, info.source, tslot);
            }
        }
    }

    /// Saca una entrada de *tried* y la devuelve a *new* (si hay lugar) o la descarta.
    fn evict_from_tried(&mut self, id: u64, now: u64) {
        let Some(info) = self.entries.get(&id).cloned() else {
            return;
        };
        let tslot = self.tried_slot(&info.addr);
        if let Some(s) = self.tried_table.get_mut(tslot) {
            *s = None;
        }
        self.n_tried -= 1;
        let nslot = self.new_slot(&info.addr, info.source);
        let free = match self.new_table.get(nslot).copied().flatten() {
            None => true,
            Some(o) => self.entries.get(&o).is_none_or(|i| i.is_terrible(now)),
        };
        if free {
            if let Some(o) = self.new_table.get(nslot).copied().flatten() {
                self.remove_id(o);
            }
            if let Some(s) = self.new_table.get_mut(nslot) {
                *s = Some(id);
            }
            if let Some(i) = self.entries.get_mut(&id) {
                i.in_tried = false;
            }
            self.n_new += 1;
        } else {
            self.entries.remove(&id);
            self.by_addr.remove(&info.addr);
        }
    }

    /// Elige una dirección para conectar. `new_only`: solo de *new* (conexiones de prueba).
    pub fn select(&self, new_only: bool, now: u64) -> Option<SocketAddr> {
        self.select_where(new_only, now, |_| true)
    }

    /// Elige al azar entre las entradas que cumplen `ok`: mitad y mitad entre *tried* y *new*
    /// (si ambas tienen candidatas) y, dentro de la tabla, con peso 0,66^intentos (1 % si se
    /// probó hace menos de 10 min), como Bitcoin Core. Un solo recorrido: el costo no depende
    /// de cuán llena esté la tabla, y no hay reintentos a ciegas.
    pub fn select_where<F: Fn(&AddrInfo) -> bool>(
        &self,
        new_only: bool,
        now: u64,
        ok: F,
    ) -> Option<SocketAddr> {
        let mut tried: Vec<&AddrInfo> = Vec::new();
        let mut new: Vec<&AddrInfo> = Vec::new();
        for i in self.entries.values() {
            if !ok(i) {
                continue;
            }
            if i.in_tried {
                if !new_only {
                    tried.push(i);
                }
            } else {
                new.push(i);
            }
        }
        let pool = if !tried.is_empty() && (new.is_empty() || rand_u64() & 1 == 0) {
            tried
        } else {
            new
        };
        let total: f64 = pool.iter().map(|i| i.chance(now)).sum();
        if pool.is_empty() || total <= 0.0 {
            return None;
        }
        let mut r = rand_u64() as f64 / u64::MAX as f64 * total;
        for i in &pool {
            r -= i.chance(now);
            if r <= 0.0 {
                return Some(i.addr);
            }
        }
        pool.last().map(|i| i.addr)
    }

    /// Respuesta a `getaddr`: hasta el 23 % de la libreta y como máximo `max`, sin las
    /// inservibles, en orden aleatorio.
    pub fn get_addr(&self, max: usize, now: u64) -> Vec<AddrEntry> {
        let limit = (self.entries.len() * GETADDR_MAX_PCT / 100).min(max);
        let mut all: Vec<&AddrInfo> = self.entries.values().collect();
        // Mezcla de Fisher-Yates.
        for i in (1..all.len()).rev() {
            all.swap(i, rand_below(i + 1));
        }
        all.into_iter()
            .filter(|i| !i.is_terrible(now))
            .take(limit)
            .map(|i| AddrEntry {
                time: i.time,
                services: i.services,
                addr: i.addr,
            })
            .collect()
    }

    /// Todas las direcciones (para pruebas y diagnóstico).
    pub fn all(&self) -> Vec<AddrInfo> {
        self.entries.values().cloned().collect()
    }

    /// Cubetas de *new* ocupadas (para pruebas).
    pub fn occupied_new_buckets(&self) -> BTreeSet<usize> {
        self.new_table
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.map(|_| i / BUCKET_SIZE))
            .collect()
    }

    /// Serializa a `peers.dat`.
    pub fn to_file_bytes(&self) -> Vec<u8> {
        let mut o = Vec::new();
        o.extend_from_slice(&self.key);
        o.push(u8::from(self.allow_local));
        write_varint(&mut o, self.entries.len() as u64);
        let mut ids: Vec<_> = self.entries.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let Some(i) = self.entries.get(&id) else {
                continue;
            };
            o.extend_from_slice(&addr_key(&i.addr));
            let src = match i.source {
                IpAddr::V4(v) => v.to_ipv6_mapped(),
                IpAddr::V6(v) => v,
            };
            o.extend_from_slice(&src.octets());
            i.services.encode(&mut o);
            i.time.encode(&mut o);
            i.last_try.encode(&mut o);
            i.last_success.encode(&mut o);
            i.attempts.encode(&mut o);
            o.push(u8::from(i.in_tried));
        }
        store::seal(FILE_MAGIC, FILE_VERSION, &o)
    }

    /// Lee `peers.dat`. Las cubetas se recalculan con la llave guardada.
    pub fn from_file_bytes(b: &[u8], allow_local: bool, now: u64) -> Result<Self, DecodeError> {
        let payload =
            store::open(FILE_MAGIC, FILE_VERSION, b).ok_or(DecodeError::Invalid("peers.dat"))?;
        let mut r = Reader::new(payload);
        let key = r.array::<32>()?;
        let saved_local = u8::decode(&mut r)? == 1;
        let mut am = Self::with_key(key, allow_local);
        let n = r.len_prefix(MAX_FILE_ENTRIES)?;
        for _ in 0..n {
            let ip = canonical_ip(IpAddr::V6(r.array::<16>()?.into()));
            let port = u16::decode(&mut r)?;
            let source = canonical_ip(IpAddr::V6(r.array::<16>()?.into()));
            let services = u64::decode(&mut r)?;
            let time = u64::decode(&mut r)?;
            let last_try = u64::decode(&mut r)?;
            let last_success = u64::decode(&mut r)?;
            let attempts = u32::decode(&mut r)?;
            let tried = u8::decode(&mut r)? == 1;
            let addr = SocketAddr::new(ip, port);
            // Una libreta guardada en regtest no se mezcla con una red pública.
            if saved_local && !allow_local && !is_routable(&addr) {
                continue;
            }
            am.add(
                &[AddrEntry {
                    time,
                    services,
                    addr,
                }],
                source,
                now,
            );
            let Some(id) = am.by_addr.get(&addr).copied() else {
                continue;
            };
            if let Some(i) = am.entries.get_mut(&id) {
                i.last_try = last_try;
                i.attempts = attempts;
            }
            if tried {
                let slot = am.tried_slot(&addr);
                if am.tried_table.get(slot).copied().flatten().is_none() {
                    am.move_to_tried(id, &addr, source, slot);
                }
            }
            if let Some(i) = am.entries.get_mut(&id) {
                i.last_success = last_success;
            }
        }
        if !r.is_empty() {
            return Err(DecodeError::TrailingBytes);
        }
        Ok(am)
    }

    /// Guarda en disco de forma atómica.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        store::write_atomic(path, &self.to_file_bytes())
    }

    /// Carga desde disco; si no existe o está dañado, empieza vacía (sin pánico).
    pub fn load(path: &Path, allow_local: bool, now: u64) -> Self {
        let Some(raw) = store::read_limited(path) else {
            return Self::new(allow_local);
        };
        match Self::from_file_bytes(&raw, allow_local, now) {
            Ok(am) => am,
            Err(e) => {
                warn!(path = %path.display(), "peers.dat dañado ({e}); se empieza vacía");
                Self::new(allow_local)
            }
        }
    }
}

/// Limitador de `addr` por par (cubeta de fichas): 0,1 direcciones/s, tope 1.000. Empieza con
/// una ficha y recibe 1.000 cuando le pedimos `getaddr`, como Bitcoin Core.
#[derive(Clone, Debug)]
pub struct AddrRateLimiter {
    tokens: f64,
    last: f64,
}

/// Direcciones por segundo que se aceptan de un par.
pub const ADDR_RATE_PER_SEC: f64 = 0.1;

impl AddrRateLimiter {
    /// Nuevo, en el instante `now` (segundos, con fracción).
    pub fn new(now: f64) -> Self {
        Self {
            tokens: 1.0,
            last: now,
        }
    }
    /// Le pedimos `getaddr`: puede responder con hasta 1.000.
    pub fn on_getaddr_sent(&mut self) {
        self.tokens = (self.tokens + MAX_ADDR as f64).min(MAX_ADDR as f64);
    }
    /// Cuántas de `n` direcciones se procesan ahora (el resto se descarta).
    pub fn take(&mut self, n: usize, now: f64) -> usize {
        let dt = (now - self.last).max(0.0);
        self.last = now;
        self.tokens = (self.tokens + dt * ADDR_RATE_PER_SEC).min(MAX_ADDR as f64);
        let ok = (self.tokens.floor().max(0.0) as usize).min(n);
        self.tokens -= ok as f64;
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn entry(a: SocketAddr) -> AddrEntry {
        AddrEntry {
            time: NOW - 100,
            services: 1,
            addr: a,
        }
    }

    fn v4(a: u8, b: u8, c: u8, d: u8) -> SocketAddr {
        SocketAddr::from(([a, b, c, d], 9733))
    }

    fn src(a: u8, b: u8) -> IpAddr {
        IpAddr::from([a, b, 1, 1])
    }

    fn am() -> AddrMan {
        AddrMan::with_key([7; 32], false)
    }

    #[test]
    fn no_enrutables_se_descartan() {
        let mut m = am();
        let bad = [
            v4(10, 0, 0, 1),
            v4(127, 0, 0, 1),
            v4(192, 168, 1, 1),
            v4(192, 0, 2, 1),
            v4(100, 64, 0, 1),
            v4(0, 1, 2, 3),
            SocketAddr::from(([8, 8, 8, 8], 0)),
            "[fe80::1]:9733".parse().unwrap_or(v4(10, 0, 0, 1)),
            "[2001:db8::1]:9733".parse().unwrap_or(v4(10, 0, 0, 1)),
        ];
        assert_eq!(m.add(&bad.map(entry), src(1, 2), NOW), 0);
        assert_eq!(m.add(&[entry(v4(8, 8, 8, 8))], src(1, 2), NOW), 1);
        // En regtest sí se aceptan (todos los nodos están en 127.0.0.1).
        let mut r = AddrMan::with_key([7; 32], true);
        assert_eq!(r.add(&[entry(v4(127, 0, 0, 1))], src(1, 2), NOW), 1);
    }

    #[test]
    fn fecha_futura_se_descarta() {
        let mut m = am();
        let mut e = entry(v4(8, 8, 8, 8));
        e.time = NOW + MAX_FUTURE_SECS + 1;
        assert_eq!(m.add(&[e], src(1, 2), NOW), 0);
        e.time = NOW + MAX_FUTURE_SECS;
        assert_eq!(m.add(&[e], src(1, 2), NOW), 1);
    }

    #[test]
    fn distribucion_en_cubetas() {
        let mut m = am();
        // 5.000 direcciones de 5.000 orígenes distintos se reparten por casi todas las cubetas.
        let mut n = 0;
        for i in 0..5_000u32 {
            let [a, b, c, d] = (0x0b00_0000 + i * 7919).to_be_bytes();
            let o = (i % 200) as u8;
            n += m.add(
                &[entry(v4(a.max(11), b, c, d))],
                src(o + 1, (i / 200) as u8),
                NOW,
            );
        }
        assert!(n > 4_500, "agregadas {n}");
        let used = m.occupied_new_buckets().len();
        assert!(used > 900, "cubetas usadas {used} de {NEW_BUCKETS}");
    }

    #[test]
    fn un_origen_no_llena_la_tabla() {
        let mut m = am();
        // Un atacante en un solo /16 anuncia 50.000 direcciones de 50.000 grupos distintos.
        for i in 0..50_000u32 {
            let [_, b, c, d] = i.to_be_bytes();
            let a = 20 + (i % 150) as u8;
            m.add(&[entry(v4(a, b ^ c, c, d))], src(66, 77), NOW);
        }
        let used = m.occupied_new_buckets().len() as u64;
        assert!(
            used <= NEW_BUCKETS_PER_SOURCE_GROUP,
            "un origen ocupa {used} cubetas (máx. {NEW_BUCKETS_PER_SOURCE_GROUP})"
        );
        assert!(m.size_new() <= (NEW_BUCKETS_PER_SOURCE_GROUP as usize) * BUCKET_SIZE);
    }

    #[test]
    fn good_mueve_a_tried() {
        let mut m = am();
        let a = v4(8, 8, 8, 8);
        m.add(&[entry(a)], src(1, 2), NOW);
        assert_eq!((m.size_new(), m.size_tried()), (1, 0));
        m.good(&a, NOW);
        assert_eq!((m.size_new(), m.size_tried()), (0, 1));
        assert!(
            m.get(&a)
                .is_some_and(|i| i.in_tried && i.last_success == NOW)
        );
    }

    /// Busca dos direcciones que caigan en la misma posición de *tried*.
    fn colliding(m: &AddrMan) -> (SocketAddr, SocketAddr) {
        let mut seen: HashMap<usize, SocketAddr> = HashMap::new();
        for i in 0..1_000_000u32 {
            let [_, b, c, d] = i.to_be_bytes();
            let a = v4(8, b, c, d);
            if let Some(prev) = seen.insert(m.tried_slot(&a), a) {
                return (prev, a);
            }
        }
        unreachable!("siempre hay colisiones")
    }

    #[test]
    fn test_before_evict_conserva_la_vieja_si_responde() {
        let mut m = am();
        let (old, new) = colliding(&m);
        m.add(&[entry(old), entry(new)], src(1, 2), NOW);
        m.good(&old, NOW);
        m.good(&new, NOW + 10);
        // No la expulsa: queda pendiente y se pide probar la vieja.
        assert!(m.get(&old).is_some_and(|i| i.in_tried));
        assert!(m.get(&new).is_some_and(|i| !i.in_tried));
        assert_eq!(m.select_tried_collision(), Some(old));
        // La vieja responde a la prueba: se queda; la nueva vuelve a *new*.
        m.good(&old, NOW + 20);
        m.resolve_collisions(NOW + 30);
        assert!(m.get(&old).is_some_and(|i| i.in_tried));
        assert!(m.get(&new).is_some_and(|i| !i.in_tried));
        assert_eq!(m.select_tried_collision(), None);
    }

    #[test]
    fn test_before_evict_reemplaza_la_vieja_si_no_responde() {
        let mut m = am();
        let (old, new) = colliding(&m);
        m.add(&[entry(old), entry(new)], src(1, 2), NOW);
        m.good(&old, NOW);
        let later = NOW + REPLACEMENT_SECS + 100;
        m.good(&new, later);
        assert_eq!(m.select_tried_collision(), Some(old));
        // La prueba a la vieja falla.
        m.attempt(&old, true, later + 5);
        m.resolve_collisions(later + 10);
        assert!(m.get(&new).is_some_and(|i| i.in_tried));
        assert!(m.get(&old).is_none_or(|i| !i.in_tried));
        assert_eq!(m.size_tried(), 1);
    }

    #[test]
    fn persistencia_ida_y_vuelta() {
        let mut m = am();
        for i in 1..=200u8 {
            m.add(&[entry(v4(8, i, 1, 2))], src(i, 1), NOW);
        }
        m.good(&v4(8, 5, 1, 2), NOW);
        m.attempt(&v4(8, 6, 1, 2), true, NOW);
        let b = m.to_file_bytes();
        let r = AddrMan::from_file_bytes(&b, false, NOW).unwrap_or_else(|_| unreachable!());
        assert_eq!(r.len(), m.len());
        assert_eq!(r.size_tried(), 1);
        assert_eq!(r.key, m.key);
        let mut a = m.all();
        let mut c = r.all();
        a.sort_by_key(|i| i.addr);
        c.sort_by_key(|i| i.addr);
        assert_eq!(a, c);
        // Y en disco, con escritura atómica.
        let dir = std::env::temp_dir().join(format!("quantic-addrman-{}", std::process::id()));
        let p = dir.join("peers.dat");
        assert!(m.save(&p).is_ok());
        assert_eq!(AddrMan::load(&p, false, NOW).len(), m.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn archivo_corrupto_se_ignora() {
        let mut m = am();
        m.add(&[entry(v4(8, 8, 8, 8))], src(1, 2), NOW);
        let mut b = m.to_file_bytes();
        if let Some(x) = b.get_mut(40) {
            *x ^= 0x55;
        }
        assert!(AddrMan::from_file_bytes(&b, false, NOW).is_err());
        let dir = std::env::temp_dir().join(format!("quantic-addrman-c-{}", std::process::id()));
        let p = dir.join("peers.dat");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&p, &b);
        assert!(AddrMan::load(&p, false, NOW).is_empty());
        let _ = std::fs::write(&p, [0u8; 3]);
        assert!(AddrMan::load(&p, false, NOW).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_addr_entrega_23_por_ciento() {
        let mut m = am();
        for i in 1..=200u8 {
            m.add(&[entry(v4(8, i, 1, 2))], src(i, 1), NOW);
        }
        let n = m.len();
        assert_eq!(m.get_addr(MAX_ADDR, NOW).len(), n * 23 / 100);
        assert_eq!(m.get_addr(10, NOW).len(), 10);
    }

    #[test]
    fn select_devuelve_algo_conocido() {
        let mut m = am();
        assert_eq!(m.select(false, NOW), None);
        m.add(&[entry(v4(8, 8, 8, 8))], src(1, 2), NOW);
        assert_eq!(m.select(false, NOW), Some(v4(8, 8, 8, 8)));
        assert_eq!(m.select(true, NOW), Some(v4(8, 8, 8, 8)));
        m.good(&v4(8, 8, 8, 8), NOW);
        assert_eq!(m.select(true, NOW), None, "feelers solo usan new");
    }

    #[test]
    fn regtest_no_pierde_nodos_locales_por_choques() {
        // 200 nodos en 127.0.0.1 con puertos distintos, todos anunciados por el mismo origen.
        let mut m = AddrMan::with_key([9; 32], true);
        for p in 0..200u16 {
            let a = SocketAddr::from(([127, 0, 0, 1], 20_000 + p));
            m.add(&[entry(a)], IpAddr::from([127, 0, 0, 1]), NOW);
        }
        assert!(m.len() >= 198, "se guardaron {}", m.len());
    }

    #[test]
    fn limitador_de_addr() {
        let mut l = AddrRateLimiter::new(0.0);
        assert_eq!(l.take(1000, 0.0), 1, "sin pedirlas, una por vez");
        assert_eq!(l.take(1000, 5.0), 0);
        assert_eq!(l.take(1000, 10.0), 1, "0,1 por segundo");
        l.on_getaddr_sent();
        assert_eq!(l.take(1000, 10.0), 1000, "respuesta a getaddr");
        assert_eq!(l.take(1000, 10.0), 0);
    }
}
