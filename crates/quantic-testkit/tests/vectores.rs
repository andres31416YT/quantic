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

/// C10: 20 bloques encadenados (bytes y límite duro → tarifa base siguiente).
#[test]
fn vectores_de_tarifa_base() {
    use quantic_consensus::fees::{base_fee_target, next_base_fee};
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/base_fee.json")).unwrap();
    let bloques = v["bloques"].as_array().unwrap();
    assert_eq!(bloques.len(), 20);
    let mut base = bloques[0]["base"].as_u64().unwrap();
    for (i, b) in bloques.iter().enumerate() {
        assert_eq!(
            base,
            b["base"].as_u64().unwrap(),
            "bloque {i}: base de entrada"
        );
        let next = next_base_fee(
            base,
            b["bytes"].as_u64().unwrap(),
            base_fee_target(b["limite_duro"].as_u64().unwrap()),
        );
        assert_eq!(next, b["base_siguiente"].as_u64().unwrap(), "bloque {i}");
        base = next;
    }
}

/// C13: clave, C y codificación de la salida de commit.
#[test]
fn vectores_de_commit_reveal() {
    use quantic_consensus::commit_reveal::{commit_key, commitment};
    use quantic_primitives::{Amount, Decodable, Encodable, Hash48, TxOut};
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/commit_reveal.json")).unwrap();
    let h = |k: &str| {
        Hash48(
            hex::decode(v[k].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        )
    };
    let (leaf, txid) = (h("hash_hoja"), h("txid_reveal"));
    assert_eq!(commit_key(&leaf), h("clave"));
    assert_eq!(commitment(&txid, &leaf), h("c"));
    let out = TxOut::commit(h("clave"), h("c"));
    let hex_out = hex::encode(out.to_bytes());
    assert_eq!(hex_out, v["salida_commit_hex"].as_str().unwrap());
    assert_eq!(TxOut::from_bytes(&out.to_bytes()).unwrap(), out);
    let pay = TxOut::pay(Amount(5), Hash48([0x11; 48]));
    assert_eq!(
        hex::encode(pay.to_bytes()),
        v["salida_pago_valor_5_hex"].as_str().unwrap()
    );
    // Estricto: una salida de valor 0 sin C no decodifica.
    let truncated = &out.to_bytes()[..56];
    assert!(TxOut::from_bytes(truncated).is_err());
}
