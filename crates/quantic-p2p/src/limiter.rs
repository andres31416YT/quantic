//! Tope de apretones de manos entrantes.
//!
//! Cada apretón cuesta una decapsulación ML-KEM-1024 y un X25519. Sin tope, un atacante
//! podría abrir miles de conexiones a la vez solo para gastar CPU. Se limita a
//! [`MAX_CONCURRENT_HANDSHAKES`] simultáneos y a [`MAX_HANDSHAKES_PER_IP_PER_MIN`] por IP y
//! por minuto. El permiso se suelta al terminar el apretón (bien o mal), no al cerrar la
//! conexión.
use std::{collections::HashMap, net::IpAddr, sync::Arc};

use parking_lot::Mutex;

use crate::banman::canonical_ip;

/// Apretones de manos entrantes simultáneos.
pub const MAX_CONCURRENT_HANDSHAKES: usize = 8;
/// Apretones de manos por IP y por minuto.
pub const MAX_HANDSHAKES_PER_IP_PER_MIN: u32 = 6;
/// IPs distintas recordadas a la vez (tope de memoria).
const MAX_TRACKED_IPS: usize = 16_384;
const WINDOW_SECS: u64 = 60;

/// Motivo de rechazo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Ya hay demasiados apretones en curso.
    Busy,
    /// Esta IP superó su cuota del minuto.
    IpRate,
}

#[derive(Default)]
struct Inner {
    active: usize,
    per_ip: HashMap<IpAddr, (u64, u32)>,
}

/// Limitador compartido por el bucle de `accept()`.
#[derive(Clone)]
pub struct HandshakeLimiter {
    max_concurrent: usize,
    per_ip_per_min: u32,
    inner: Arc<Mutex<Inner>>,
}

/// Permiso de un apretón en curso; al soltarlo se libera el cupo.
pub struct HandshakePermit {
    inner: Arc<Mutex<Inner>>,
}

impl Drop for HandshakePermit {
    fn drop(&mut self) {
        let mut i = self.inner.lock();
        i.active = i.active.saturating_sub(1);
    }
}

impl Default for HandshakeLimiter {
    fn default() -> Self {
        Self::new(MAX_CONCURRENT_HANDSHAKES, MAX_HANDSHAKES_PER_IP_PER_MIN)
    }
}

impl HandshakeLimiter {
    /// Limitador con topes propios (regtest usa un tope por IP mayor: todo es 127.0.0.1).
    pub fn new(max_concurrent: usize, per_ip_per_min: u32) -> Self {
        Self {
            max_concurrent,
            per_ip_per_min,
            inner: Arc::new(Mutex::new(Inner::default())),
        }
    }

    /// Pide cupo para un apretón de `ip` en el segundo `now`.
    pub fn try_acquire(&self, ip: IpAddr, now: u64) -> Result<HandshakePermit, Refused> {
        let ip = canonical_ip(ip);
        let mut i = self.inner.lock();
        if i.active >= self.max_concurrent {
            return Err(Refused::Busy);
        }
        if i.per_ip.len() >= MAX_TRACKED_IPS && !i.per_ip.contains_key(&ip) {
            i.per_ip
                .retain(|_, (start, _)| now < start.saturating_add(WINDOW_SECS));
            if i.per_ip.len() >= MAX_TRACKED_IPS {
                return Err(Refused::Busy);
            }
        }
        let e = i.per_ip.entry(ip).or_insert((now, 0));
        if now >= e.0.saturating_add(WINDOW_SECS) {
            *e = (now, 0);
        }
        if e.1 >= self.per_ip_per_min {
            return Err(Refused::IpRate);
        }
        e.1 += 1;
        i.active += 1;
        Ok(HandshakePermit {
            inner: self.inner.clone(),
        })
    }

    /// Apretones en curso.
    pub fn active(&self) -> usize {
        self.inner.lock().active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u8) -> IpAddr {
        IpAddr::from([192, 0, 2, n])
    }

    #[test]
    fn tope_de_simultaneos() {
        let l = HandshakeLimiter::default();
        let permits: Vec<_> = (0..MAX_CONCURRENT_HANDSHAKES)
            .filter_map(|n| l.try_acquire(ip(n as u8), 0).ok())
            .collect();
        assert_eq!(permits.len(), MAX_CONCURRENT_HANDSHAKES);
        assert_eq!(l.try_acquire(ip(200), 0).err(), Some(Refused::Busy));
        drop(permits);
        assert_eq!(l.active(), 0);
        assert!(l.try_acquire(ip(200), 0).is_ok());
    }

    #[test]
    fn tope_por_ip_y_por_minuto() {
        let l = HandshakeLimiter::default();
        for _ in 0..MAX_HANDSHAKES_PER_IP_PER_MIN {
            // Cada permiso se suelta enseguida: lo que se limita es la cantidad por minuto.
            assert!(l.try_acquire(ip(1), 10).is_ok());
        }
        assert_eq!(l.try_acquire(ip(1), 10).err(), Some(Refused::IpRate));
        assert_eq!(l.try_acquire(ip(1), 69).err(), Some(Refused::IpRate));
        // Otra IP no se ve afectada.
        assert!(l.try_acquire(ip(2), 10).is_ok());
        // Pasado el minuto, la IP vuelve a tener cupo.
        assert!(l.try_acquire(ip(1), 70).is_ok());
    }

    #[test]
    fn ipv4_mapeada_cuenta_como_la_misma_ip() {
        let l = HandshakeLimiter::new(100, 1);
        assert!(l.try_acquire(ip(1), 0).is_ok());
        let mapped: IpAddr = "::ffff:192.0.2.1".parse().unwrap_or(ip(9));
        assert_eq!(l.try_acquire(mapped, 0).err(), Some(Refused::IpRate));
    }
}
