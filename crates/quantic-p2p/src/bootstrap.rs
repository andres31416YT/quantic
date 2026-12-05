//! Arranque sin pares: semillas DNS y lista fija de respaldo.
//!
//! Orden (lo aplica el gestor de conexiones):
//! 1. Anclas, luego `peers.dat`.
//! 2. Si la libreta tiene menos de 1.000 direcciones, o no hay salientes a los 11 s, se consultan
//!    **todas** las semillas DNS, se mezclan los resultados y cada dirección se anota con su
//!    semilla de origen (para las cubetas de *new*).
//! 3. Si a los 60 s sigue sin salientes, se usa la lista fija.
//! 4. Con salientes sanas, no se vuelven a usar las semillas.
//!
//! Las respuestas DNS se aceptan solo si **todos** sus registros vienen validados por DNSSEC;
//! si no, se descarta la respuesta entera. Una semilla aporta como máximo
//! [`MAX_ADDRS_PER_SEED`] direcciones por consulta.
use std::{
    future::Future,
    net::{IpAddr, Ipv6Addr},
    pin::Pin,
};

use quantic_crypto::hash::tagged;
use tracing::warn;

/// Direcciones que puede aportar una semilla DNS por consulta.
pub const MAX_ADDRS_PER_SEED: usize = 256;

/// Un registro A/AAAA de una respuesta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DnsAnswer {
    /// Dirección.
    pub ip: IpAddr,
    /// ¿La validó DNSSEC hasta un ancla de confianza?
    pub secure: bool,
}

/// Futuro de una consulta.
pub type ResolveFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<DnsAnswer>, String>> + Send + 'a>>;

/// Resolvedor de semillas (inyectable para pruebas).
pub trait SeedResolver: Send + Sync {
    /// Registros A y AAAA de `host`.
    fn resolve<'a>(&'a self, host: &'a str) -> ResolveFuture<'a>;
}

/// Filtra una respuesta: con `require_dnssec`, si algún registro no es seguro se descarta
/// entera. Nunca devuelve más de [`MAX_ADDRS_PER_SEED`].
pub fn accept_answers(host: &str, answers: &[DnsAnswer], require_dnssec: bool) -> Vec<IpAddr> {
    if require_dnssec && answers.iter().any(|a| !a.secure) {
        warn!(seed = host, "respuesta DNS sin DNSSEC válido; se descarta");
        return Vec::new();
    }
    answers
        .iter()
        .take(MAX_ADDRS_PER_SEED)
        .map(|a| a.ip)
        .collect()
}

/// Prefijo interno `fd6b:88c0:8724::/48` (como Bitcoin Core) para anotar el origen de una
/// dirección que vino de una semilla, que no tiene IP propia.
const INTERNAL_PREFIX: [u8; 6] = [0xfd, 0x6b, 0x88, 0xc0, 0x87, 0x24];

/// "Origen" de las direcciones de una semilla: una IPv6 interna derivada de su nombre. Cada
/// semilla queda en su propio grupo, así una sola no puede llenar la libreta.
pub fn seed_source(name: &str) -> IpAddr {
    let h = tagged("quantic/seed-source", &[name.as_bytes()]);
    let mut o = [0u8; 16];
    o[..6].copy_from_slice(&INTERNAL_PREFIX);
    o[6..].copy_from_slice(&h.0[..10]);
    IpAddr::V6(Ipv6Addr::from(o))
}

/// ¿Es un origen interno (semilla)?
pub fn is_internal(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v) if v.octets()[..6] == INTERNAL_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::addrman::ip_group;

    fn ans(n: u8, secure: bool) -> DnsAnswer {
        DnsAnswer {
            ip: IpAddr::from([8, 8, 8, n]),
            secure,
        }
    }

    #[test]
    fn sin_dnssec_se_descarta_entera() {
        let mixed = [ans(1, true), ans(2, false)];
        assert!(accept_answers("s", &mixed, true).is_empty());
        assert_eq!(accept_answers("s", &mixed, false).len(), 2);
        assert_eq!(accept_answers("s", &[ans(1, true)], true).len(), 1);
    }

    #[test]
    fn tope_de_256_por_semilla() {
        let many: Vec<_> = (0..300u32)
            .map(|i| DnsAnswer {
                ip: IpAddr::from(i.to_be_bytes()),
                secure: true,
            })
            .collect();
        assert_eq!(accept_answers("s", &many, true).len(), MAX_ADDRS_PER_SEED);
    }

    #[test]
    fn cada_semilla_es_su_propio_grupo() {
        let a = seed_source("seed1.example");
        let b = seed_source("seed2.example");
        assert!(is_internal(a) && is_internal(b));
        assert_ne!(ip_group(a), ip_group(b));
        assert_eq!(seed_source("seed1.example"), a);
    }
}
