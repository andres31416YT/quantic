#![no_main]
//! Mensajes P2P arbitrarios no deben provocar pánico ni reservas enormes.
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = quantic_p2p::message::Message::decode(data);
});
