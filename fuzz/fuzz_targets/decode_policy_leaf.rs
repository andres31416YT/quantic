#![no_main]
//! Hoja de política 0x03 (C22): decodificar y re-codificar da los mismos bytes (la codificación
//! es canónica), una hoja decodificada cumple las reglas de forma, `mldsa_sig_count` da su `k`
//! y nunca hay pánico.
use libfuzzer_sys::fuzz_target;
use quantic_script::{
    Leaf,
    leaf::{POLICY_MAX_K, POLICY_MAX_N, PolicyLeaf, mldsa_sig_count},
};

fuzz_target!(|data: &[u8]| {
    let Some(p) = PolicyLeaf::decode(data) else {
        // Con el byte de versión delante, `Leaf::decode` tampoco la acepta.
        let mut b = vec![0x03];
        b.extend_from_slice(data);
        assert_eq!(Leaf::decode(&b), None);
        return;
    };
    assert!(p.is_valid());
    let k = usize::from(p.k);
    assert!(k >= 1 && k <= p.keys.len() && p.keys.len() <= POLICY_MAX_N && k <= POLICY_MAX_K);
    let enc = p.encode();
    assert_eq!(&enc[1..], data, "no canónica");
    assert_eq!(Leaf::decode(&enc), Some(Leaf::Policy(p.clone())));
    assert_eq!(mldsa_sig_count(Some(&enc)), u64::from(p.k));
    assert!(Leaf::Policy(p).needs_commit_reveal());
});
