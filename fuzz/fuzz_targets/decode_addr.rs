#![no_main]
//! Mensajes `addr` arbitrarios: sin pánico, sin reservas por encima del tope de 1.000,
//! y lo que se decodifica se vuelve a codificar igual.
use libfuzzer_sys::fuzz_target;
use quantic_p2p::message::{Message, TAG_ADDR};

fuzz_target!(|data: &[u8]| {
    let mut b = Vec::with_capacity(data.len() + 1);
    b.push(TAG_ADDR);
    b.extend_from_slice(data);
    if let Ok(m) = Message::decode(&b) {
        let Message::Addr(v) = &m else { panic!("tipo cambiado") };
        assert!(v.len() <= quantic_p2p::MAX_ADDR);
        assert_eq!(Message::decode(&m.encode()).ok(), Some(m));
    }
});
