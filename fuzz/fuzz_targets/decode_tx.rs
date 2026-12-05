#![no_main]
//! Decodificar y re-codificar debe dar los mismos bytes (codificación canónica) y nunca entrar en pánico.
use libfuzzer_sys::fuzz_target;
use quantic_primitives::{Decodable, Encodable, Transaction};

fuzz_target!(|data: &[u8]| {
    if let Ok(tx) = Transaction::from_bytes(data) {
        assert_eq!(tx.to_bytes(), data);
    }
});
