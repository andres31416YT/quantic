#![no_main]
//! AuxPoW arbitraria: nunca pánico.
use libfuzzer_sys::fuzz_target;
use quantic_primitives::{AuxPow, Decodable, Hash48};

fuzz_target!(|data: &[u8]| {
    if let Ok(a) = AuxPow::from_bytes(data) {
        let _ = quantic_consensus::auxpow::check_auxpow(&a, &Hash48([1; 48]), b"QNTCBLK:", ruint::aliases::U256::MAX);
    }
});
