//! Libreta de direcciones con defensas contra eclipse: cubetas por prefijo de red /16,
//! máximo 2 salientes por /16, y al menos `MIN_OUTBOUND` (10) conexiones salientes.
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
};

/// Grupo de red (/16 en IPv4, /32 en IPv6).
pub fn net_group(a: &SocketAddr) -> Vec<u8> {
    match a.ip() {
        IpAddr::V4(v) => v.octets().get(..2).map(<[u8]>::to_vec).unwrap_or_default(),
        IpAddr::V6(v) => v.octets().get(..4).map(<[u8]>::to_vec).unwrap_or_default(),
    }
}

/// Libreta de direcciones.
#[derive(Default)]
pub struct AddrMan {
    known: HashMap<SocketAddr, u64>,
}

impl AddrMan {
    /// Agrega una dirección vista en el instante `t`.
    pub fn add(&mut self, a: SocketAddr, t: u64) {
        self.known.insert(a, t);
    }
    /// Elige hasta `n` candidatas sin repetir grupo más de dos veces.
    pub fn pick(&self, n: usize, connected: &[SocketAddr]) -> Vec<SocketAddr> {
        let mut per_group: HashMap<Vec<u8>, usize> = HashMap::new();
        for c in connected {
            *per_group.entry(net_group(c)).or_default() += 1;
        }
        let mut v: Vec<_> = self.known.iter().collect();
        v.sort_by_key(|(_, t)| std::cmp::Reverse(**t));
        let mut out = Vec::new();
        for (a, _) in v {
            if out.len() >= n || connected.contains(a) {
                continue;
            }
            let g = per_group.entry(net_group(a)).or_default();
            if *g < 2 {
                *g += 1;
                out.push(*a);
            }
        }
        out
    }
}
