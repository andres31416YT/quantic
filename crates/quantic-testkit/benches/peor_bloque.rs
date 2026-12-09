#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Peor bloque por firmas (L2-3): bloque de 8 MB lleno de entradas 0x01 contra uno lleno de
//! entradas 0x03 12-de-12, todas firmadas de verdad. Mide `check_block` + `connect_block`.
//!
//! ```text
//! cargo bench -p quantic-testkit --bench peor_bloque --features dual-verify
//! ```
use criterion::{Criterion, criterion_group, criterion_main};
use quantic_consensus::{
    ChainParams,
    validation::{BlockContext, check_block, connect_block},
};
use quantic_primitives::Encodable;
use quantic_testkit::peor_bloque::{Hoja, peor_bloque};

const HEIGHT: u64 = 10_000;

fn ctx(params: &ChainParams) -> BlockContext<'_> {
    BlockContext {
        params,
        height: HEIGHT,
        median_time_past: 0,
        now: 2,
        expected_bits: params.pow_limit_bits,
        base_fee: 1,
        size_limits: (params.max_block_bytes, params.max_block_bytes),
        emergency: false,
        commits: None,
        mtp: None,
    }
}

fn bench(c: &mut Criterion) {
    let params = ChainParams::mainnet();
    let costo = std::env::var("QTC_COSTO_FIRMA")
        .ok()
        .map(|v| v.parse().unwrap());
    let mut g = c.benchmark_group(if cfg!(feature = "dual-verify") {
        "peor_bloque_doble"
    } else {
        "peor_bloque_simple"
    });
    g.sample_size(10);
    for h in [Hoja::Hibrida, Hoja::Politica12] {
        let b = peor_bloque(
            h,
            HEIGHT,
            params.pow_limit_bits,
            params.max_block_bytes,
            true,
            costo,
        );
        check_block(&b.block, &ctx(&params)).expect("check_block");
        connect_block(&b.block, &b.utxos, &ctx(&params)).expect("connect_block");
        eprintln!(
            "{h:?}: {} B, {} entradas, {} firmas ML-DSA-87",
            b.block.to_bytes().len(),
            b.entradas,
            b.firmas
        );
        let run = || {
            check_block(&b.block, &ctx(&params)).unwrap();
            connect_block(&b.block, &b.utxos, &ctx(&params)).unwrap()
        };
        for threads in [1usize, 4, 8, 16] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            g.bench_function(format!("{h:?}/{threads}_hilos"), |bn| {
                bn.iter(|| pool.install(run))
            });
        }
        g.bench_function(format!("{h:?}/todos_los_nucleos"), |bn| bn.iter(run));
    }
    g.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
