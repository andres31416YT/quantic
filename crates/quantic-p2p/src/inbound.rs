//! Bucle de conexiones entrantes: filtra antes del apretón de manos.
//!
//! Orden: IP baneada → se cierra; sin cupo en [`HandshakeLimiter`] → se cierra; si no,
//! se lanza [`run_peer`] con el permiso, que se suelta al terminar el apretón.
use std::{net::IpAddr, sync::Arc};

use tokio::{
    net::TcpListener,
    sync::{Notify, mpsc},
};
use tracing::{debug, info};

use crate::{
    banman::BanMan,
    limiter::{HandshakeLimiter, HandshakePermit, Refused},
    peer::{Link, PeerContext, PeerEvent, run_peer, unix_now},
};

/// Por qué se cerró una entrante sin apretón de manos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// IP baneada.
    Banned,
    /// Sin cupo de apretones.
    Limited(Refused),
}

/// Decide si una entrante de `ip` puede empezar el apretón de manos.
pub fn admit(
    banman: &BanMan,
    limiter: &HandshakeLimiter,
    ip: IpAddr,
    now: u64,
) -> Result<HandshakePermit, Rejected> {
    if banman.is_banned(ip, now) {
        return Err(Rejected::Banned);
    }
    limiter.try_acquire(ip, now).map_err(Rejected::Limited)
}

/// Decide, ya pasados el baneo y el limitador, si se acepta una entrante (cupos de entrantes,
/// desalojo). Devuelve con qué cortarla después, o `None` para rechazarla.
pub trait InboundPolicy: Send + Sync {
    /// Llamado al aceptar el socket, antes del apretón de manos.
    fn admit(&self, addr: std::net::SocketAddr) -> Option<Arc<Notify>>;
}

/// Acepta todas (pruebas).
pub struct AcceptAll;
impl InboundPolicy for AcceptAll {
    fn admit(&self, _: std::net::SocketAddr) -> Option<Arc<Notify>> {
        Some(Arc::new(Notify::new()))
    }
}

/// Acepta entrantes para siempre.
pub async fn serve(
    listener: TcpListener,
    ctx: Arc<PeerContext>,
    limiter: HandshakeLimiter,
    policy: Arc<dyn InboundPolicy>,
    events: mpsc::Sender<PeerEvent>,
) {
    loop {
        let Ok((stream, addr)) = listener.accept().await else {
            continue;
        };
        match admit(&ctx.banman, &limiter, addr.ip(), unix_now()) {
            Err(why) => {
                // Se suelta el socket sin leer ni escribir nada.
                debug!(%addr, ?why, "entrante rechazada antes del apretón");
            }
            Ok(permit) => {
                let Some(close) = policy.admit(addr) else {
                    debug!(%addr, "sin cupo de entrantes; se cierra");
                    continue;
                };
                info!(%addr, "conexión entrante");
                crate::peer::sin_nagle(&stream, addr);
                let link = Link {
                    addr,
                    outbound: false,
                    permit: Some(permit),
                    close,
                };
                tokio::spawn(run_peer(stream, link, ctx.clone(), events.clone()));
            }
        }
    }
}
