#![no_main]
//! Salida de commit (C13): decodificar y re-codificar da los mismos bytes, una salida
//! decodificada siempre está bien formada (`reveal` presente si y solo si el valor es 0) y nunca
//! hay pánico.
use libfuzzer_sys::fuzz_target;
use quantic_primitives::{Decodable, Encodable, TxOut};

fuzz_target!(|data: &[u8]| {
    if let Ok(o) = TxOut::from_bytes(data) {
        assert!(o.is_well_formed());
        assert_eq!(o.to_bytes(), data);
    }
});
