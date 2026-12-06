#![no_main]
//! `fee_estimates.dat`: nunca hay pánico, y lo que se acepta re-codifica a los mismos bytes y
//! da estimaciones sin pánico para todos los objetivos.
use libfuzzer_sys::fuzz_target;
use quantic_mempool::FeeEstimator;

fuzz_target!(|data: &[u8]| {
    if let Ok(e) = FeeEstimator::decode(data) {
        assert_eq!(e.encode(), data);
        for t in [1, 3, 6, 12, 100] {
            let _ = e.estimate(t);
        }
    }
});
