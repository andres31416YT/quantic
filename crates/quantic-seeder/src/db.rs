//! Base de nodos del sembrador: qué probar, cuándo, y quién es bueno.
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::Path,
};

use quantic_p2p::{
    addrman::is_routable, banman::canonical_ip, message::MIN_PEER_PROTO_VERSION,
    peer::NODE_NETWORK, store,
};

use crate::stats::Availability;

/// Tope de nodos conocidos (la red es hostil: no se crece sin límite).
pub const MAX_NODES: usize = 100_000;
/// Un nodo vivo se vuelve a probar cada 20 min.
pub const RETRY_GOOD_SECS: u64 = 1_200;
/// Primer reintento de un nodo que falló; se duplica con cada fallo seguido.
pub const RETRY_BAD_BASE_SECS: u64 = 600;
/// Tope del reintento.
pub const RETRY_BAD_MAX_SECS: u64 = 86_400;
/// Mientras se prueba, nadie más lo toma.
pub const IN_FLIGHT_SECS: u64 = 300;
/// "Vivo" exige un sondeo exitoso más reciente que esto.
pub const FRESH_SECS: u64 = 7_200;
/// Fallos seguidos tras los que se olvida un nodo que nunca respondió.
pub const FORGET_AFTER_FAILS: u32 = 8;

const FILE_MAGIC: [u8; 4] = *b"QSED";
const FILE_VERSION: u8 = 1;

/// Lo que anunció un nodo en el último apretón de manos exitoso.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    /// Servicios.
    pub services: u64,
    /// Versión de protocolo.
    pub version: u32,
    /// Altura.
    pub height: u64,
}

/// Un nodo.
#[derive(Clone, Debug, Default)]
pub struct Node {
    /// Disponibilidad.
    pub avail: Availability,
    /// Último sondeo (0 = nunca).
    pub last_try: u64,
    /// Último sondeo exitoso.
    pub last_success: u64,
    /// ¿El último sondeo salió bien?
    pub last_ok: bool,
    /// Fallos seguidos.
    pub fails: u32,
    /// Sondeos.
    pub total: u32,
    /// Sondeos exitosos.
    pub success: u32,
    /// Datos del último éxito.
    pub seen: Option<Seen>,
    /// Próximo sondeo.
    pub next_try: u64,
}

/// Reglas de la red.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// Puerto exigido: el DNS solo da IP, así que un nodo en otro puerto no sirve de semilla.
    /// `None` solo en pruebas.
    pub port: Option<u16>,
    /// Aceptar direcciones locales (regtest).
    pub allow_local: bool,
}

/// Base de nodos.
#[derive(Debug)]
pub struct SeedDb {
    nodes: HashMap<SocketAddr, Node>,
    rules: Rules,
}

fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(canonical_ip(a.ip()), a.port())
}

impl SeedDb {
    /// Vacía.
    pub fn new(rules: Rules) -> Self {
        Self {
            nodes: HashMap::new(),
            rules,
        }
    }

    /// Nodos conocidos.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// ¿Vacía?
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Un nodo.
    pub fn get(&self, a: &SocketAddr) -> Option<&Node> {
        self.nodes.get(&canonical(*a))
    }

    fn acceptable(&self, a: &SocketAddr) -> bool {
        if a.port() == 0 || self.rules.port.is_some_and(|p| p != a.port()) {
            return false;
        }
        self.rules.allow_local || is_routable(a)
    }

    /// Agrega direcciones nuevas (las que no cumplen las reglas se ignoran). Devuelve cuántas.
    pub fn add(&mut self, addrs: impl IntoIterator<Item = SocketAddr>) -> usize {
        let mut n = 0;
        for a in addrs {
            if self.nodes.len() >= MAX_NODES {
                break;
            }
            let a = canonical(a);
            if !self.acceptable(&a) || self.nodes.contains_key(&a) {
                continue;
            }
            self.nodes.insert(a, Node::default());
            n += 1;
        }
        n
    }

    /// Hasta `max` nodos que toca probar; quedan reservados [`IN_FLIGHT_SECS`].
    pub fn take_due(&mut self, now: u64, max: usize) -> Vec<SocketAddr> {
        let mut out = Vec::new();
        for (a, n) in &mut self.nodes {
            if out.len() >= max {
                break;
            }
            if n.next_try <= now {
                n.next_try = now + IN_FLIGHT_SECS;
                out.push(*a);
            }
        }
        out
    }

    /// Resultado de un sondeo.
    pub fn report(&mut self, a: SocketAddr, now: u64, result: Option<Seen>) {
        let a = canonical(a);
        let Some(n) = self.nodes.get_mut(&a) else {
            return;
        };
        let age = if n.last_try == 0 {
            u64::MAX / 4
        } else {
            now.saturating_sub(n.last_try)
        };
        let ok = result.is_some();
        n.avail.update(ok, age);
        n.last_try = now;
        n.last_ok = ok;
        n.total = n.total.saturating_add(1);
        if let Some(seen) = result {
            n.success = n.success.saturating_add(1);
            n.last_success = now;
            n.fails = 0;
            n.seen = Some(seen);
            n.next_try = now + RETRY_GOOD_SECS;
        } else {
            n.fails = n.fails.saturating_add(1);
            if n.success == 0 && n.fails >= FORGET_AFTER_FAILS {
                self.nodes.remove(&a);
                return;
            }
            let shift = n.fails.saturating_sub(1).min(16);
            n.next_try = now + (RETRY_BAD_BASE_SECS << shift).min(RETRY_BAD_MAX_SECS);
        }
    }

    /// ¿Es bueno para darlo por DNS? Vivo en el último sondeo (y reciente), nodo completo,
    /// protocolo actual, puerto de la red y fiable en alguna ventana (o nuevo y sin fallos).
    pub fn is_good(&self, a: &SocketAddr, now: u64) -> bool {
        let Some(n) = self.nodes.get(&canonical(*a)) else {
            return false;
        };
        let Some(seen) = n.seen else {
            return false;
        };
        if !n.last_ok
            || now.saturating_sub(n.last_success) > FRESH_SECS
            || seen.services & NODE_NETWORK == 0
            || seen.version < MIN_PEER_PROTO_VERSION
            || !self.acceptable(a)
        {
            return false;
        }
        (n.total <= 3 && n.success == n.total) || n.avail.reliable()
    }

    /// IP de los nodos buenos.
    pub fn good(&self, now: u64) -> Vec<IpAddr> {
        self.nodes
            .keys()
            .filter(|a| self.is_good(a, now))
            .map(|a| a.ip())
            .collect()
    }

    /// Guarda las direcciones (no las estadísticas: al arrancar se vuelven a medir).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut p = Vec::with_capacity(4 + self.nodes.len() * 18);
        p.extend_from_slice(&(self.nodes.len() as u32).to_le_bytes());
        for a in self.nodes.keys() {
            let ip = match a.ip() {
                IpAddr::V4(v) => v.to_ipv6_mapped(),
                IpAddr::V6(v) => v,
            };
            p.extend_from_slice(&ip.octets());
            p.extend_from_slice(&a.port().to_le_bytes());
        }
        store::write_atomic(path, &store::seal(FILE_MAGIC, FILE_VERSION, &p))
    }

    /// Carga lo guardado; un archivo corrupto se ignora.
    pub fn load(&mut self, path: &Path) -> usize {
        let Some(bytes) = store::read_limited(path) else {
            return 0;
        };
        let Some(p) = store::open(FILE_MAGIC, FILE_VERSION, &bytes) else {
            return 0;
        };
        let Some((n, rest)) = p.split_first_chunk::<4>() else {
            return 0;
        };
        let n = (u32::from_le_bytes(*n) as usize).min(MAX_NODES);
        let addrs = rest.chunks_exact(18).take(n).filter_map(|c| {
            let ip: [u8; 16] = c.get(..16)?.try_into().ok()?;
            let port: [u8; 2] = c.get(16..18)?.try_into().ok()?;
            Some(SocketAddr::new(
                IpAddr::V6(ip.into()),
                u16::from_le_bytes(port),
            ))
        });
        let addrs: Vec<_> = addrs.collect();
        self.add(addrs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen() -> Option<Seen> {
        Some(Seen {
            services: NODE_NETWORK,
            version: MIN_PEER_PROTO_VERSION,
            height: 0,
        })
    }

    fn db() -> SeedDb {
        SeedDb::new(Rules {
            port: Some(9733),
            allow_local: false,
        })
    }

    #[test]
    fn filtra_puerto_y_direcciones_no_enrutables() {
        let mut d = db();
        let n = d.add([
            "8.8.8.8:9733".parse().unwrap(),
            "8.8.8.8:1234".parse().unwrap(),
            "10.0.0.1:9733".parse().unwrap(),
            "127.0.0.1:9733".parse().unwrap(),
            "[::ffff:8.8.8.8]:9733".parse().unwrap(),
        ]);
        assert_eq!(
            n, 1,
            "solo la pública en el puerto de la red; la v4-mapeada es la misma"
        );
    }

    #[test]
    fn solo_vivos_son_buenos() {
        let mut d = db();
        let up: SocketAddr = "8.8.8.8:9733".parse().unwrap();
        let down: SocketAddr = "9.9.9.9:9733".parse().unwrap();
        d.add([up, down]);
        let mut now = 1_000_000;
        for _ in 0..5 {
            for a in d.take_due(now, 10) {
                d.report(a, now, if a == up { seen() } else { None });
            }
            now += RETRY_GOOD_SECS;
        }
        assert!(d.is_good(&up, now));
        assert!(!d.is_good(&down, now));
        // Un solo fallo reciente lo saca de la lista, aunque su historial sea bueno.
        d.report(up, now, None);
        assert!(!d.is_good(&up, now));
        assert!(d.good(now).is_empty());
    }

    #[test]
    fn sin_nodo_completo_no_es_bueno() {
        let mut d = db();
        let a: SocketAddr = "8.8.8.8:9733".parse().unwrap();
        d.add([a]);
        d.report(
            a,
            10,
            Some(Seen {
                services: 0,
                version: MIN_PEER_PROTO_VERSION,
                height: 0,
            }),
        );
        assert!(!d.is_good(&a, 10));
    }

    #[test]
    fn olvida_al_que_nunca_respondio_y_espacia_reintentos() {
        let mut d = db();
        let a: SocketAddr = "8.8.8.8:9733".parse().unwrap();
        d.add([a]);
        let mut now = 0;
        let mut prev = 0;
        for i in 0..FORGET_AFTER_FAILS {
            assert_eq!(d.take_due(now, 1), vec![a], "sondeo {i}");
            d.report(a, now, None);
            if let Some(n) = d.get(&a) {
                assert!(n.next_try - now >= prev);
                prev = n.next_try - now;
                now = n.next_try;
            }
        }
        assert!(d.is_empty());
    }

    #[test]
    fn guarda_y_carga() {
        let dir = std::env::temp_dir().join(format!("qseed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("seeds.dat");
        let mut d = db();
        d.add([
            "8.8.8.8:9733".parse().unwrap(),
            "[2001:db8::1]:9733".parse().unwrap(),
        ]);
        d.save(&path).unwrap();
        let mut e = db();
        assert_eq!(e.load(&path), d.len());
        std::fs::write(&path, b"basura").unwrap();
        assert_eq!(db().load(&path), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
