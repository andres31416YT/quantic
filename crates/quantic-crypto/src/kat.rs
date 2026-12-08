//! Vectores oficiales para ML-DSA-87, ML-KEM-1024 y SLH-DSA (M0-10).
//!
//! - **ACVP** (NIST, `usnistgov/ACVP-Server`): solo los grupos de nuestros parámetros.
//! - **Wycheproof** (C2SP): casos límite e inválidos.
//!
//! Los archivos están en `spec/vectors/kat/`; procedencia y sumas en su `README.md`. Las pruebas
//! pasan por las mismas funciones que usa el nodo, no por las bibliotecas directamente.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use serde_json::Value;

use crate::{kem, mldsa, slhdsa};

fn load(name: &str) -> Value {
    let path = format!(
        "{}/../../spec/vectors/kat/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    serde_json::from_str(&std::fs::read_to_string(&path).expect(&path)).unwrap()
}

fn hx(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().unwrap_or_default()).unwrap()
}

/// Recorre los casos de todos los grupos. Devuelve cuántos corrió.
fn each(file: &Value, mut f: impl FnMut(&Value, &Value)) -> usize {
    let mut n = 0;
    for g in file["testGroups"].as_array().unwrap() {
        for t in g["tests"].as_array().unwrap() {
            f(g, t);
            n += 1;
        }
    }
    n
}

fn wy_valid(t: &Value) -> bool {
    match t["result"].as_str().unwrap() {
        "valid" => true,
        "invalid" => false,
        other => panic!("tcId {}: resultado {other}", t["tcId"]),
    }
}

// ---------------------------------------------------------------- ML-DSA-87

#[test]
fn acvp_mldsa87_keygen() {
    let n = each(&load("acvp_mldsa87_keygen.json"), |_, t| {
        let seed: [u8; 32] = hx(&t["seed"]).try_into().unwrap();
        let pk = mldsa::SecretKey::from_seed(&seed).public();
        assert_eq!(pk, hx(&t["pk"]), "tcId {}", t["tcId"]);
    });
    assert_eq!(n, 25);
}

#[test]
fn acvp_mldsa87_sigver() {
    let n = each(&load("acvp_mldsa87_sigver.json"), |_, t| {
        let ok = mldsa::verify(
            &hx(&t["pk"]),
            &hx(&t["message"]),
            &hx(&t["context"]),
            &hx(&t["signature"]),
        )
        .is_ok();
        assert_eq!(
            ok,
            t["testPassed"].as_bool().unwrap(),
            "tcId {} {}",
            t["tcId"],
            t["reason"]
        );
    });
    assert_eq!(n, 15);
}

#[test]
fn wycheproof_mldsa87_verify() {
    let n = each(&load("wycheproof_mldsa_87_verify_test.json"), |g, t| {
        let ok = mldsa::verify(
            &hx(&g["publicKey"]),
            &hx(&t["msg"]),
            &hx(&t["ctx"]),
            &hx(&t["sig"]),
        )
        .is_ok();
        assert_eq!(
            ok,
            wy_valid(t),
            "tcId {} {} {}",
            t["tcId"],
            t["comment"],
            t["flags"]
        );
    });
    assert_eq!(n, 241);
}

/// Firma determinista (`rnd` = 0, o el `rnd` del caso) desde la semilla: debe dar exactamente
/// la firma del vector. Comprueba también el armado de M' = 0 ‖ |ctx| ‖ ctx ‖ msg.
#[test]
fn wycheproof_mldsa87_sign_seed() {
    let mut firmados = 0;
    let n = each(&load("wycheproof_mldsa_87_sign_seed_test.json"), |g, t| {
        let id = &t["tcId"];
        // Casos de la interfaz interna (con mu y sin mensaje): no la exponemos.
        if t.get("msg").is_none() {
            return;
        }
        let seed: Result<[u8; 32], _> = hx(&g["privateSeed"]).try_into();
        let rnd: [u8; 32] = t.get("rnd").map_or([0; 32], |r| hx(r).try_into().unwrap());
        let out = seed.ok().and_then(|s| {
            let sk = mldsa::SecretKey::from_seed(&s);
            assert_eq!(sk.public(), hx(&g["publicKey"]), "tcId {id}");
            sk.sign_with_rnd(&hx(&t["msg"]), &hx(&t["ctx"]), &rnd).ok()
        });
        match (wy_valid(t), out) {
            (true, Some(sig)) => {
                assert_eq!(sig, hx(&t["sig"]), "tcId {id} {}", t["comment"]);
                firmados += 1;
            }
            (false, None) => {}
            (v, o) => panic!(
                "tcId {id} {}: esperado {v}, firmó {}",
                t["comment"],
                o.is_some()
            ),
        }
    });
    assert_eq!(n, 96);
    assert!(firmados >= 70, "firmó {firmados}");
}

// -------------------------------------------------------------- ML-KEM-1024

#[test]
fn acvp_mlkem1024_keygen() {
    use ml_kem::KeyExport;
    let n = each(&load("acvp_mlkem1024_keygen.json"), |_, t| {
        let mut seed = hx(&t["d"]);
        seed.extend(hx(&t["z"]));
        let dk = kem::dk_from_seed(&seed.try_into().unwrap());
        assert_eq!(
            dk.encapsulation_key().to_bytes().to_vec(),
            hx(&t["ek"]),
            "tcId {}",
            t["tcId"]
        );
    });
    assert_eq!(n, 25);
}

#[test]
fn acvp_mlkem1024_encaps_y_chequeo_de_llave() {
    let n = each(&load("acvp_mlkem1024_encapdecap.json"), |g, t| {
        let id = &t["tcId"];
        match g["function"].as_str().unwrap() {
            "encapsulation" => {
                let m: [u8; 32] = hx(&t["m"]).try_into().unwrap();
                let (c, k) = kem::encapsulate(&hx(&t["ek"]), &m).unwrap();
                assert_eq!(c, hx(&t["c"]), "tcId {id}");
                assert_eq!(k.to_vec(), hx(&t["k"]), "tcId {id}");
            }
            "encapsulationKeyCheck" => {
                let ok = kem::encapsulate(&hx(&t["ek"]), &[0; 32]).is_ok();
                assert_eq!(
                    ok,
                    t["testPassed"].as_bool().unwrap(),
                    "tcId {id} {}",
                    t["reason"]
                );
            }
            f => panic!("función {f}"),
        }
    });
    assert_eq!(n, 35);
}

#[test]
fn wycheproof_mlkem1024_keygen_seed() {
    use ml_kem::KeyExport;
    let n = each(
        &load("wycheproof_mlkem_1024_keygen_seed_test.json"),
        |_, t| {
            let dk = kem::dk_from_seed(&hx(&t["seed"]).try_into().unwrap());
            assert_eq!(
                dk.encapsulation_key().to_bytes().to_vec(),
                hx(&t["ek"]),
                "tcId {}",
                t["tcId"]
            );
        },
    );
    assert_eq!(n, 100);
}

/// Encapsular: las llaves no reducidas (módulo) o de largo incorrecto se rechazan.
#[test]
fn wycheproof_mlkem1024_encaps() {
    let n = each(&load("wycheproof_mlkem_1024_encaps_test.json"), |_, t| {
        let m: [u8; 32] = hx(&t["m"]).try_into().unwrap();
        let out = kem::encapsulate(&hx(&t["ek"]), &m);
        match (wy_valid(t), out) {
            (true, Ok((c, k))) => {
                assert_eq!(c, hx(&t["c"]), "tcId {}", t["tcId"]);
                assert_eq!(k.to_vec(), hx(&t["K"]), "tcId {}", t["tcId"]);
            }
            (false, Err(_)) => {}
            (v, o) => panic!(
                "tcId {} {}: esperado {v}, dio {}",
                t["tcId"],
                t["comment"],
                o.is_ok()
            ),
        }
    });
    assert_eq!(n, 269);
}

/// Decapsular desde la semilla, con rechazo implícito: un texto cifrado alterado o al azar da
/// el secreto pseudoaleatorio esperado, no un error.
#[test]
fn wycheproof_mlkem1024_decaps() {
    use ml_kem::KeyExport;
    let n = each(&load("wycheproof_mlkem_1024_test.json"), |_, t| {
        let seed: Result<[u8; 64], _> = hx(&t["seed"]).try_into();
        let out = seed.ok().and_then(|s| {
            let dk = kem::dk_from_seed(&s);
            assert_eq!(
                dk.encapsulation_key().to_bytes().to_vec(),
                hx(&t["ek"]),
                "tcId {}",
                t["tcId"]
            );
            kem::decapsulate(&dk, &hx(&t["c"])).ok()
        });
        match (wy_valid(t), out) {
            (true, Some(k)) => assert_eq!(k.to_vec(), hx(&t["K"]), "tcId {}", t["tcId"]),
            (false, None) => {}
            (v, o) => panic!(
                "tcId {} {}: esperado {v}, dio {}",
                t["tcId"],
                t["flags"],
                o.is_some()
            ),
        }
    });
    assert_eq!(n, 202);
}

// ------------------------------------------------------------------ SLH-DSA

fn slh_params(name: &str) -> slhdsa::Params {
    match name {
        "SLH-DSA-SHA2-256s" => slhdsa::Params::Sha2_256s,
        "SLH-DSA-SHA2-192s" => slhdsa::Params::Sha2_192s,
        other => panic!("conjunto {other}"),
    }
}

#[test]
fn acvp_slhdsa_keygen() {
    let n = each(&load("acvp_slhdsa_keygen.json"), |g, t| {
        let p = slh_params(g["parameterSet"].as_str().unwrap());
        // Nuestro formato de semilla: sk_seed ‖ sk_prf ‖ pk_seed, completado a 96 bytes.
        let mut seed = [0u8; 96];
        let mat = [hx(&t["skSeed"]), hx(&t["skPrf"]), hx(&t["pkSeed"])].concat();
        seed[..mat.len()].copy_from_slice(&mat);
        assert_eq!(
            slhdsa::public_from_seed(p, &seed),
            hx(&t["pk"]),
            "tcId {}",
            t["tcId"]
        );
    });
    assert_eq!(n, 20);
}

#[test]
fn acvp_slhdsa_sigver() {
    let n = each(&load("acvp_slhdsa_sigver.json"), |g, t| {
        let p = slh_params(g["parameterSet"].as_str().unwrap());
        let ok = slhdsa::verify(
            p,
            &hx(&t["pk"]),
            &hx(&t["message"]),
            &hx(&t["context"]),
            &hx(&t["signature"]),
        )
        .is_ok();
        assert_eq!(
            ok,
            t["testPassed"].as_bool().unwrap(),
            "tcId {} {}",
            t["tcId"],
            t["reason"]
        );
    });
    assert_eq!(n, 28);
}

// ------------------------------------------------------- Pruebas diferenciales

/// Las dos implementaciones de ML-DSA-87 (RustCrypto y libcrux) dan el mismo veredicto en
/// todos los casos de Wycheproof y en miles de firmas alteradas un bit, un byte o un tramo.
#[cfg(feature = "dual-verify")]
#[test]
fn mldsa87_las_dos_implementaciones_coinciden() {
    let mut casos = 0usize;
    let mut check = |pk: &[u8], msg: &[u8], ctx: &[u8], sig: &[u8]| {
        let (a, b) = mldsa::verify_each(pk, msg, ctx, sig);
        assert_eq!(a, b, "RustCrypto {a}, libcrux {b}");
        casos += 1;
    };
    let v = load("wycheproof_mldsa_87_verify_test.json");
    each(&v, |g, t| {
        let pk = hx(&g["publicKey"]);
        let (msg, ctx, sig) = (hx(&t["msg"]), hx(&t["ctx"]), hx(&t["sig"]));
        check(&pk, &msg, &ctx, &sig);
        if pk.len() != mldsa::PK_LEN || sig.len() != mldsa::SIG_LEN {
            return;
        }
        // Alteraciones deterministas, repartidas por toda la firma.
        for i in (0..sig.len()).step_by(97) {
            let mut s = sig.clone();
            s[i] ^= 1 << (i % 8);
            check(&pk, &msg, &ctx, &s);
        }
        let mut s = sig.clone();
        s[mldsa::SIG_LEN - 1] = 0xff;
        check(&pk, &msg, &ctx, &s);
        let mut p = pk.clone();
        p[1000] ^= 0x80;
        check(&p, &msg, &ctx, &sig);
    });
    assert!(casos > 10_000, "{casos}");
}
