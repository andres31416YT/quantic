#![no_main]
//! Testigos arbitrarios contra una salida arbitraria: nunca pánico, nunca aceptación espuria
//! de una hoja conocida (comprobado aparte con vectores).
use libfuzzer_sys::fuzz_target;
use quantic_primitives::{Decodable, Transaction, TxOut, Amount, Hash48};
use quantic_script::{ScriptFlags, verify_input};

fuzz_target!(|data: &[u8]| {
    if let Ok(tx) = Transaction::from_bytes(data) {
        let spent = vec![TxOut { value: Amount(1), commitment: Hash48([0; 48]) }; tx.inputs.len()];
        for i in 0..tx.inputs.len() {
            let _ = verify_input(&tx, i, &spent, ScriptFlags::default());
        }
    }
});
