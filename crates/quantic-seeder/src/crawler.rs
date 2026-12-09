//! Rastreador: abre una conexión P2P normal (transporte híbrido, apretón de manos completo),
//! pide direcciones y cierra.
use std::{net::SocketAddr, sync::Arc, time::Duration};

use parking_lot::Mutex;
use quantic_p2p::{
    MAX_ADDR,
    message::{AddrEntry, Message},
    peer::{Link, PeerContext, PeerEvent, run_peer, unix_now},
};
use tokio::{
    net::TcpStream,
    sync::{Notify, Semaphore, mpsc},
    time::{Instant, sleep_until, timeout},
};
use tracing::debug;

use crate::db::{SeedDb, Seen};

/// Plazos de un sondeo.
#[derive(Clone, Copy, Debug)]
pub struct ProbeTiming {
    /// Conexión TCP + apretón de manos.
    pub handshake: Duration,
    /// Espera de la respuesta a `getaddr` tras el apretón de manos.
    pub addr_wait: Duration,
}

impl Default for ProbeTiming {
    fn default() -> Self {
        Self {
            handshake: Duration::from_secs(20),
            addr_wait: Duration::from_secs(10),
        }
    }
}

/// Resultado de un sondeo exitoso.
#[derive(Clone, Debug)]
pub struct ProbeOk {
    /// Lo que anunció.
    pub seen: Seen,
    /// Direcciones que compartió (como mucho [`MAX_ADDR`]).
    pub addrs: Vec<AddrEntry>,
}

/// Sondea un nodo.
pub async fn probe(
    ctx: Arc<PeerContext>,
    addr: SocketAddr,
    t: ProbeTiming,
) -> Result<ProbeOk, String> {
    let stream = timeout(t.handshake, TcpStream::connect(addr))
        .await
        .map_err(|_| "sin respuesta TCP".to_string())?
        .map_err(|e| e.to_string())?;
    let (tx, mut rx) = mpsc::channel(64);
    let close = Arc::new(Notify::new());
    let link = Link {
        addr,
        outbound: true,
        permit: None,
        close: close.clone(),
    };
    let task = tokio::spawn(run_peer(stream, link, ctx, tx));
    let mut deadline = Instant::now() + t.handshake;
    let mut seen = None;
    let mut addrs = Vec::new();
    let result = loop {
        let ev = tokio::select! {
            ev = rx.recv() => ev,
            () = sleep_until(deadline) => break Err("plazo vencido".to_string()),
        };
        match ev {
            Some(PeerEvent::Ready { info, sender, .. }) => {
                seen = Some(Seen {
                    services: info.services,
                    version: info.version,
                    height: info.start_height,
                });
                deadline = Instant::now() + t.addr_wait;
                if sender.send(Message::GetAddr).await.is_err() {
                    break Err("canal cerrado".to_string());
                }
            }
            Some(PeerEvent::Message(_, Message::Addr(list))) => {
                let room = MAX_ADDR.saturating_sub(addrs.len());
                let several = list.len() > 1;
                addrs.extend(list.into_iter().take(room));
                // El primer `addr` suele ser su autoanuncio (1 entrada); la respuesta a
                // `getaddr` llega en un mensaje con varias.
                if several || addrs.len() >= MAX_ADDR {
                    break Ok(());
                }
            }
            Some(PeerEvent::Message(..)) => {}
            Some(PeerEvent::Disconnected(_, why)) => break Err(why),
            None => break Err("conexión cerrada".to_string()),
        }
    };
    close.notify_one();
    task.abort();
    match (seen, result) {
        // Sin respuesta a `getaddr` el nodo igual está vivo.
        (Some(seen), _) => Ok(ProbeOk { seen, addrs }),
        (None, Err(e)) => Err(e),
        (None, Ok(())) => Err("sin apretón de manos".to_string()),
    }
}

/// Bucle del rastreador: toma los nodos que tocan, los sondea con `concurrency` conexiones a
/// la vez y anota resultados y direcciones nuevas. No termina.
pub async fn run(
    db: Arc<Mutex<SeedDb>>,
    ctx: Arc<PeerContext>,
    concurrency: usize,
    t: ProbeTiming,
) {
    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    loop {
        let free = sem.available_permits();
        let due = if free > 0 {
            db.lock().take_due(unix_now(), free)
        } else {
            Vec::new()
        };
        for addr in due {
            let Ok(permit) = sem.clone().acquire_owned().await else {
                return;
            };
            let db = db.clone();
            let ctx = ctx.clone();
            tokio::spawn(async move {
                let r = probe(ctx, addr, t).await;
                let now = unix_now();
                let mut d = db.lock();
                match r {
                    Ok(ok) => {
                        d.report(addr, now, Some(ok.seen));
                        d.add(ok.addrs.iter().map(|e| e.addr));
                    }
                    Err(e) => {
                        debug!(%addr, "sondeo fallido: {e}");
                        d.report(addr, now, None);
                    }
                }
                drop(permit);
            });
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
