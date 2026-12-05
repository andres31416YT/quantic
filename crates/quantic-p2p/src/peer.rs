//! Bucle de un par: apretón de manos, versión, y despacho de mensajes al nodo.
use quantic_consensus::ChainParams;
use tokio::{net::TcpStream, sync::mpsc};
use tracing::{debug, warn};

use crate::{
    message::{Message, PROTOCOL_VERSION},
    transport::{accept, cipher::TransportError, connect},
};

/// Evento hacia el nodo.
#[derive(Debug)]
pub enum PeerEvent {
    /// Mensaje recibido de un par.
    Message(std::net::SocketAddr, Message),
    /// Par desconectado (con motivo).
    Disconnected(std::net::SocketAddr, String),
}

/// Ejecuta un par hasta que se desconecte. `outbound` indica si lo iniciamos nosotros.
pub async fn run_peer(
    stream: TcpStream,
    outbound: bool,
    params: ChainParams,
    height: u64,
    events: mpsc::Sender<PeerEvent>,
) -> Result<(), TransportError> {
    let addr = stream.peer_addr()?;
    let mut s = if outbound {
        connect(stream, params.magic).await?
    } else {
        accept(stream, params.magic).await?
    };
    let nonce = u64::from_le_bytes(quantic_crypto::rng::array::<8>()?);
    s.writer
        .send(
            &Message::Version {
                version: PROTOCOL_VERSION,
                services: 1,
                height,
                nonce,
            }
            .encode(),
        )
        .await?;
    loop {
        let frame = s.reader.recv().await?;
        let msg = match Message::decode(&frame) {
            Ok(m) => m,
            Err(e) => {
                warn!(%addr, "mensaje inválido: {e}; se desconecta");
                let _ = events
                    .send(PeerEvent::Disconnected(addr, e.to_string()))
                    .await;
                return Ok(());
            }
        };
        match &msg {
            Message::Version { .. } => s.writer.send(&Message::Verack.encode()).await?,
            Message::Ping(n) => s.writer.send(&Message::Pong(*n).encode()).await?,
            _ => {}
        }
        debug!(%addr, ?msg, "recibido");
        if events.send(PeerEvent::Message(addr, msg)).await.is_err() {
            return Ok(());
        }
    }
}
