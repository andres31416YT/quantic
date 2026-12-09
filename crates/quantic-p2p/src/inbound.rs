//! Bucle de conexiones entrantes: filtra antes del apretón de manos.
//!
//! Orden: IP baneada → se cierra; sin cupo en [`HandshakeLimiter`] → se cierra; si no,
//! se lanza [`run_peer`] con el permiso, que se suelta al terminar el apretón.
use std::{net::IpAddr, sync::Arc};

use tokio::{net::TcpListener, sync::mpsc};
use tracing::{debug, info};

use crate::{
    banman::BanMan,
    limiter::{HandshakeLimiter, HandshakePermit, Refused},
    peer::{PeerContext, PeerEvent, run_peer, unix_now},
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

/// Acepta entrantes para siempre.
pub async fn serve(
    listener: TcpListener,
    ctx: Arc<PeerContext>,
    limiter: HandshakeLimiter,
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
                info!(%addr, "conexión entrante");
                tokio::spawn(run_peer(
                    stream,
                    addr,
                    false,
                    ctx.clone(),
                    Some(permit),
                    events.clone(),
                ));
            }
        }
    }
}
