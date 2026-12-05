#![no_main]
//! Un bloque decodificado se re-codifica a los mismos bytes; nunca hay pánico.
use libfuzzer_sys::fuzz_target;
use quantic_primitives::{Block, Decodable, Encodable};

fuzz_target!(|data: &[u8]| {
    if let Ok(b) = Block::from_bytes(data) {
        assert_eq!(b.to_bytes(), data);
    }
});
