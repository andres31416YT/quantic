//! Puntaje de mal comportamiento y baneos.
//!
//! Cada conexión acumula puntos según [`Misbehavior::weight`]. Al llegar a [`BAN_THRESHOLD`]
//! se desconecta y su IP queda baneada [`BAN_SECS`]. Los baneos se guardan en
//! `<datadir>/banlist.dat` y se cargan al arrancar. Las conexiones entrantes de una IP baneada
//! se cierran justo después de `accept()`, antes del apretón de manos: no se gasta CPU de
//! ML-KEM en ellas.
//!
//! | Falta | Puntos | Efecto además del puntaje |
//! | --- | --- | --- |
//! | Mensaje mal formado | 100 | Baneo inmediato |
//! | Encabezado con PoW inválido | 100 | Baneo inmediato |
//! | Transacción inválida por consenso | 100 | Baneo inmediato (una no estándar no suma) |
//! | `addr` con más de 1.000 direcciones | 20 | Se ignora el mensaje |
//! | Mensaje antes de `verack` | 10 | Se desconecta |
//! | `version` o `verack` repetido | 1 | Se ignora |
use std::{
    collections::HashMap,
    net::IpAddr,
    path::{Path, PathBuf},
};

use parking_lot::Mutex;
use quantic_primitives::{
    Decodable, Encodable,
    encode::{Reader, write_varint},
};
use tracing::warn;

use crate::store;

/// Puntaje con el que se banea.
pub const BAN_THRESHOLD: u32 = 100;
/// Duración de un baneo: 24 h.
pub const BAN_SECS: u64 = 24 * 3600;
/// Tope de entradas en la lista (una lista enorme sería en sí un ataque de memoria).
pub const MAX_BANS: usize = 100_000;

const MAGIC: [u8; 4] = *b"QBAN";
const VERSION: u8 = 1;

/// Faltas que suman puntaje.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Misbehavior {
    /// Mensaje que no se pudo decodificar.
    Malformed,
    /// Encabezado con prueba de trabajo inválida.
    InvalidPow,
    /// `addr` por encima de [`crate::MAX_ADDR`].
    AddrOversize,
    /// Mensaje distinto de `version`/`verack` antes de terminar el apretón de manos.
    BeforeVerack,
    /// `version` o `verack` repetido.
    DuplicateHandshake,
    /// Transacción inválida por consenso (firma, montos), no solo no estándar.
    InvalidTx,
}

impl Misbehavior {
    /// Puntos que suma la falta.
    pub fn weight(self) -> u32 {
        match self {
            Misbehavior::Malformed | Misbehavior::InvalidPow | Misbehavior::InvalidTx => 100,
            Misbehavior::AddrOversize => 20,
            Misbehavior::BeforeVerack => 10,
            Misbehavior::DuplicateHandshake => 1,
        }
    }
}

/// Normaliza IPv4 mapeada en IPv6 para que no se pueda esquivar un baneo cambiando de forma.
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// Lista de baneos, compartida por todas las conexiones.
pub struct BanMan {
    bans: Mutex<HashMap<IpAddr, u64>>,
    path: Option<PathBuf>,
}

impl BanMan {
    /// Lista en memoria, sin archivo (pruebas).
    pub fn in_memory() -> Self {
        Self {
            bans: Mutex::new(HashMap::new()),
            path: None,
        }
    }

    /// Carga `banlist.dat` (o empieza vacía si no existe o está dañado) y descarta los vencidos.
    pub fn load(path: &Path, now: u64) -> Self {
        let mut bans = HashMap::new();
        if let Some(raw) = store::read_limited(path) {
            match store::open(MAGIC, VERSION, &raw).and_then(|p| decode(p).ok()) {
                Some(v) => {
                    bans.extend(v.into_iter().filter(|(_, until)| *until > now));
                }
                None => warn!(path = %path.display(), "banlist.dat dañado; se ignora"),
            }
        }
        Self {
            bans: Mutex::new(bans),
            path: Some(path.to_path_buf()),
        }
    }

    /// Banea una IP hasta `now + BAN_SECS` y guarda la lista.
    pub fn ban(&self, ip: IpAddr, now: u64) {
        self.ban_until(ip, now.saturating_add(BAN_SECS), now);
    }

    /// Banea una IP hasta `until` (RPC `setban`) y guarda la lista.
    pub fn ban_until(&self, ip: IpAddr, until: u64, now: u64) {
        {
            let mut b = self.bans.lock();
            b.retain(|_, u| *u > now);
            if b.len() >= MAX_BANS && !b.contains_key(&canonical_ip(ip)) {
                warn!("lista de baneos llena; no se agrega {ip}");
                return;
            }
            b.insert(canonical_ip(ip), until);
        }
        self.save();
    }

    /// Quita un baneo.
    pub fn unban(&self, ip: IpAddr) -> bool {
        let removed = self.bans.lock().remove(&canonical_ip(ip)).is_some();
        if removed {
            self.save();
        }
        removed
    }

    /// Borra todos los baneos.
    pub fn clear(&self) {
        self.bans.lock().clear();
        self.save();
    }

    /// ¿Está baneada en el instante `now`?
    pub fn is_banned(&self, ip: IpAddr, now: u64) -> bool {
        self.bans
            .lock()
            .get(&canonical_ip(ip))
            .is_some_and(|until| *until > now)
    }

    /// Baneos vigentes, ordenados.
    pub fn list(&self, now: u64) -> Vec<(IpAddr, u64)> {
        let mut v: Vec<_> = self
            .bans
            .lock()
            .iter()
            .filter(|(_, u)| **u > now)
            .map(|(ip, u)| (*ip, *u))
            .collect();
        v.sort();
        v
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let payload = encode(&self.bans.lock());
        if let Err(e) = store::write_atomic(path, &store::seal(MAGIC, VERSION, &payload)) {
            warn!(path = %path.display(), "no se pudo guardar banlist.dat: {e}");
        }
    }
}

fn encode(bans: &HashMap<IpAddr, u64>) -> Vec<u8> {
    let mut o = Vec::new();
    write_varint(&mut o, bans.len() as u64);
    for (ip, until) in bans {
        let v6 = match ip {
            IpAddr::V4(v) => v.to_ipv6_mapped(),
            IpAddr::V6(v) => *v,
        };
        o.extend_from_slice(&v6.octets());
        until.encode(&mut o);
    }
    o
}

fn decode(b: &[u8]) -> Result<Vec<(IpAddr, u64)>, quantic_primitives::DecodeError> {
    let mut r = Reader::new(b);
    let n = r.len_prefix(MAX_BANS as u64)?;
    let mut v = Vec::with_capacity(n.min(1024));
    for _ in 0..n {
        let ip = canonical_ip(IpAddr::V6(r.array::<16>()?.into()));
        v.push((ip, u64::decode(&mut r)?));
    }
    if !r.is_empty() {
        return Err(quantic_primitives::DecodeError::TrailingBytes);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap_or_else(|_| unreachable!())
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("quantic-banman-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("banlist.dat")
    }

    #[test]
    fn baneo_vence_a_las_24_h() {
        let b = BanMan::in_memory();
        b.ban(ip("192.0.2.1"), 1_000);
        assert!(b.is_banned(ip("192.0.2.1"), 1_000));
        assert!(b.is_banned(ip("192.0.2.1"), 1_000 + BAN_SECS - 1));
        assert!(!b.is_banned(ip("192.0.2.1"), 1_000 + BAN_SECS));
        assert!(!b.is_banned(ip("192.0.2.2"), 1_000));
    }

    #[test]
    fn ipv4_mapeada_no_esquiva_el_baneo() {
        let b = BanMan::in_memory();
        b.ban(ip("192.0.2.1"), 0);
        assert!(b.is_banned(ip("::ffff:192.0.2.1"), 1));
    }

    #[test]
    fn baneo_persiste_al_reiniciar() {
        let p = tmp("persiste");
        {
            let b = BanMan::load(&p, 0);
            b.ban(ip("192.0.2.1"), 100);
            b.ban(ip("2001:db8::1"), 100);
        }
        // "Reinicio": se carga de nuevo desde disco.
        let b = BanMan::load(&p, 200);
        assert!(b.is_banned(ip("192.0.2.1"), 200));
        assert!(b.is_banned(ip("2001:db8::1"), 200));
        assert_eq!(b.list(200).len(), 2);
        // Al cargar después del vencimiento, los baneos viejos se descartan.
        let b = BanMan::load(&p, 100 + BAN_SECS);
        assert!(b.list(100 + BAN_SECS).is_empty());
        let _ = std::fs::remove_dir_all(p.parent().unwrap_or(&p));
    }

    #[test]
    fn archivo_danado_se_ignora_sin_panico() {
        let p = tmp("danado");
        {
            let b = BanMan::load(&p, 0);
            b.ban(ip("192.0.2.1"), 0);
        }
        let mut raw = std::fs::read(&p).unwrap_or_default();
        if let Some(x) = raw.get_mut(7) {
            *x ^= 0xff;
        }
        std::fs::write(&p, &raw).unwrap_or(());
        let b = BanMan::load(&p, 1);
        assert!(b.list(1).is_empty());
        std::fs::write(&p, b"basura").unwrap_or(());
        assert!(BanMan::load(&p, 1).list(1).is_empty());
        let _ = std::fs::remove_dir_all(p.parent().unwrap_or(&p));
    }

    #[test]
    fn desbanear_y_limpiar() {
        let b = BanMan::in_memory();
        b.ban(ip("192.0.2.1"), 0);
        b.ban(ip("192.0.2.2"), 0);
        assert!(b.unban(ip("192.0.2.1")));
        assert!(!b.unban(ip("192.0.2.1")));
        assert_eq!(b.list(1).len(), 1);
        b.clear();
        assert!(b.list(1).is_empty());
    }
}
