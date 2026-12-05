//! Vectores de consenso: cualquier implementación de Quantic debe reproducir estos valores.
//! Si esta prueba falla tras un cambio, ese cambio es un **hard fork**.
#![allow(clippy::unwrap_used)]

use quantic_crypto::hash::{merkle_root, sha3_384, tagged};

#[test]
fn vectores_de_hash() {
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/hashes.json")).unwrap();
    assert_eq!(
        sha3_384(b"").to_string(),
        v["sha3_384_empty"].as_str().unwrap()
    );
    assert_eq!(
        tagged("Quantic/txid", &[b"abc"]).to_string(),
        v["tagged_txid_abc"].as_str().unwrap()
    );
    let l: Vec<_> = [b"a", b"b", b"c"].iter().map(|x| sha3_384(*x)).collect();
    assert_eq!(
        merkle_root(&l).to_string(),
        v["merkle_abc"].as_str().unwrap()
    );
}
