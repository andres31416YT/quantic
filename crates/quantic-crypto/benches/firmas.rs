#![allow(clippy::expect_used)]
//! Mide verificación de firmas (comparar con simulacion-red/bench_firmas.py).
use criterion::{Criterion, criterion_group, criterion_main};
use quantic_crypto::{hybrid, mldsa, schnorr};

fn bench(c: &mut Criterion) {
    let sk = hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[3u8; 32]).expect("llave"),
        mldsa: mldsa::SecretKey::from_seed(&[9u8; 32]),
    };
    let pk = sk.public();
    let sig = sk.sign(&[1u8; 48]).expect("firma");
    c.bench_function("verificar hibrida Schnorr+ML-DSA-87", |b| {
        b.iter(|| hybrid::verify(&pk, &[1u8; 48], &sig))
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
