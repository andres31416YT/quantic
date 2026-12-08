#![no_main]
//! Secuencias arbitrarias de tramas y pasos de reloj contra la máquina de estados del par:
//! nunca entrega un mensaje al nodo antes de estar lista, y el puntaje solo sube.
use std::{net::SocketAddr, sync::Arc, time::Duration};

use libfuzzer_sys::fuzz_target;
use quantic_p2p::{
    message::Message,
    peer::{Action, LocalNonces, OurVersion, PeerFsm, State, Timeouts},
};

fuzz_target!(|data: &[u8]| {
    let ours = OurVersion {
        height: 0,
        timestamp: 0,
        addr_from: SocketAddr::from(([127, 0, 0, 1], 0)),
        relay: true,
        services: quantic_p2p::peer::NODE_NETWORK,
    };
    let Ok((mut fsm, _)) = PeerFsm::start(
        Duration::ZERO,
        Arc::new(LocalNonces::default()),
        Timeouts::default(),
        ours,
    ) else {
        return;
    };
    let mut now = Duration::ZERO;
    let mut score = 0;
    // Cada trozo: 1 byte de avance del reloj (segundos) ‖ 2 bytes de largo ‖ trama.
    let mut rest = data;
    while let [dt, l0, l1, tail @ ..] = rest {
        now += Duration::from_secs(u64::from(*dt));
        let len = usize::from(u16::from_le_bytes([*l0, *l1])).min(tail.len());
        let (frame, next) = tail.split_at(len);
        rest = next;
        let was_ready = fsm.state() == State::Ready;
        let actions = match Message::decode(frame) {
            Ok(m) => fsm.on_message(m, now),
            Err(e) => fsm.on_decode_error(frame.first().copied(), &e),
        };
        for a in &actions {
            if let Action::Deliver(_) = a {
                assert!(was_ready, "entregó un mensaje antes de estar lista");
            }
        }
        assert!(fsm.score() >= score);
        score = fsm.score();
        let stop = actions
            .iter()
            .chain(fsm.on_tick(now).iter())
            .any(|a| matches!(a, Action::Disconnect(_)));
        if stop {
            return;
        }
    }
});
