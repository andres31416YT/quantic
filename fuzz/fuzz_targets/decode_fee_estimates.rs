#![no_main]
//! `fee_estimates.dat`: nunca hay pánico, y lo que se acepta re-codifica a los mismos bytes y
//! da estimaciones sin pánico para todos los objetivos.
//!
//! El archivo exige el tamaño exacto y una suma SHA3-384 antes de mirar nada más, y un fuzzer no
//! la acierta: con solo los bytes tal cual, se quedaba en el rechazo por tamaño o suma (45
//! aristas en 87 millones de ejecuciones). Por eso cada entrada se prueba de tres formas:
//! - tal cual;
//! - como cuerpo, rellenado o cortado al tamaño exacto y con su suma correcta, para llegar a la
//!   magia, la versión y las cubetas;
//! - tras el encabezado válido de un archivo vacío, también con su suma, para llegar a las
//!   cuentas.
use libfuzzer_sys::fuzz_target;
use quantic_crypto::hash::sha3_384;
use quantic_mempool::FeeEstimator;

fn probar(data: &[u8]) {
    if let Ok(e) = FeeEstimator::decode(data) {
        assert_eq!(e.encode(), data);
        for t in [1, 3, 6, 12, 100] {
            let _ = e.estimate(t);
        }
    }
}

/// `cuerpo`, rellenado con ceros o cortado al tamaño exacto, seguido de su suma.
fn con_suma(mut cuerpo: Vec<u8>, largo: usize) -> Vec<u8> {
    cuerpo.resize(largo, 0);
    let suma = sha3_384(&cuerpo);
    cuerpo.extend_from_slice(&suma.0);
    cuerpo
}

fuzz_target!(|data: &[u8]| {
    probar(data);
    // El tamaño exacto y el encabezado salen de un archivo válido: el de un estimador vacío.
    let vacio = FeeEstimator::default().encode();
    let largo = vacio.len() - 48;
    probar(&con_suma(data.to_vec(), largo));
    // Magia, versión y número de cubetas: 7 bytes.
    let mut cuerpo = vacio[..7].to_vec();
    cuerpo.extend_from_slice(data);
    probar(&con_suma(cuerpo, largo));
});
