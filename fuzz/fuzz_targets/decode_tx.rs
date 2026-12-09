#![no_main]
//! Decodificar y re-codificar debe dar los mismos bytes (codificación canónica) y nunca entrar en pánico.
//! Desde L2-5: toda tx decodificada tiene extensiones dentro de los topes (C24), una versión 1
//! no tiene ninguna, y las extensiones pesan completas en vsize (van en los bytes base).
use libfuzzer_sys::fuzz_target;
use quantic_primitives::{
    Decodable, Encodable, Transaction,
    tx::{EXTENSIONS_MIN_VERSION, MAX_EXTENSION_BYTES, MAX_EXTENSIONS},
};

fuzz_target!(|data: &[u8]| {
    if let Ok(tx) = Transaction::from_bytes(data) {
        assert_eq!(tx.to_bytes(), data);
        assert!(tx.extensions_well_formed());
        assert!(tx.extensions.len() as u64 <= MAX_EXTENSIONS);
        assert!(tx.extensions.iter().map(|e| e.data.len()).sum::<usize>() <= MAX_EXTENSION_BYTES);
        if tx.version < EXTENSIONS_MIN_VERSION {
            assert!(tx.extensions.is_empty());
        }
        let ext: usize = tx.extensions.iter().map(|e| e.data.len() + 2).sum();
        assert!(tx.base_bytes().len() >= ext);
        assert!(tx.vsize() >= tx.base_bytes().len());
        let _ = quantic_consensus::validation::check_tx_basic(&tx);
    }
});
