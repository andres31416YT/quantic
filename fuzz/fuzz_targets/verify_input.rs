#![no_main]
//! Testigos arbitrarios: nunca pánico, nunca aceptación espuria de una hoja conocida (comprobado
//! aparte con vectores). La salida gastada compromete la hoja y la prueba del propio testigo
//! cuando se pueden leer, para llegar más allá del compromiso.
//!
//! Invariantes (L2-2 y L2-3):
//! - una hoja 0x01 o 0x02 que pasa tiene exactamente 3 elementos;
//! - una hoja 0x03 que pasa tiene exactamente `4 + k` elementos (con firmas reales: el fuzzer
//!   casi nunca llega, pero recorre forma, compromiso, hashlock y bloqueos);
//! - con la política (`discourage_unknown_leaf`) una hoja desconocida nunca pasa;
//! - sin la política, una hoja desconocida comprometida pasa con cualquier forma (≤ 16).
use libfuzzer_sys::fuzz_target;
use quantic_primitives::{Amount, Decodable, Hash48, Transaction, TxOut};
use quantic_script::{
    Leaf, ScriptError, ScriptFlags,
    leaf::root_from_path,
    verify_input,
};

fn committed(tx: &Transaction, i: usize) -> Option<Hash48> {
    let w = &tx.inputs.get(i)?.witness.0;
    let leaf = Leaf::decode(w.first()?)?;
    let proof = w.get(1).map_or(&[][..], |p| p.as_slice());
    if proof.len() % 48 != 0 {
        return None;
    }
    let path: Option<Vec<Hash48>> = proof.chunks(48).map(Hash48::from_slice).collect();
    root_from_path(&leaf.hash(), &path?)
}

fuzz_target!(|data: &[u8]| {
    let Ok(tx) = Transaction::from_bytes(data) else {
        return;
    };
    let spent: Vec<TxOut> = (0..tx.inputs.len())
        .map(|i| TxOut::pay(Amount(1), committed(&tx, i).unwrap_or(Hash48([0; 48]))))
        .collect();
    for i in 0..tx.inputs.len() {
        let w = &tx.inputs[i].witness.0;
        let leaf = w.first().and_then(|l| Leaf::decode(l));
        for recovery_active in [false, true] {
            let consensus = ScriptFlags {
                recovery_active,
                discourage_unknown_leaf: false,
            };
            let policy = ScriptFlags {
                recovery_active,
                discourage_unknown_leaf: true,
            };
            let r = verify_input(&tx, i, &spent, consensus);
            let p = verify_input(&tx, i, &spent, policy);
            match &leaf {
                Some(Leaf::Unknown { .. }) => {
                    assert_ne!(p, Ok(()), "política aceptó una hoja desconocida");
                    if committed(&tx, i).is_some() {
                        assert_eq!(r, Ok(()), "hoja desconocida comprometida rechazada");
                        assert_eq!(p, Err(ScriptError::NonStandardLeaf));
                    }
                }
                Some(Leaf::Policy(pl)) => {
                    if r.is_ok() {
                        assert_eq!(w.len(), 4 + usize::from(pl.k), "0x03 aceptada con otra forma");
                    }
                    assert_eq!(r, p, "la política cambió el resultado de la hoja 0x03");
                }
                Some(_) => {
                    if r.is_ok() {
                        assert_eq!(w.len(), 3, "hoja conocida aceptada con otra forma");
                    }
                    assert_eq!(r, p, "la política cambió el resultado de una hoja conocida");
                }
                None => assert_eq!(r, Err(ScriptError::BadWitness)),
            }
        }
    }
});
