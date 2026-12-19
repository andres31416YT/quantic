//! Versión corta de las pruebas de carga y spam (`quantic_testkit::carga`) contra 4 `quanticd`
//! regtest en 127.0.0.1. Comprueba que los escenarios se cumplen; las medidas del informe
//! (`docs/pruebas-red.md`) salen de la versión larga, que se corre a mano.
#![cfg(target_os = "linux")]
#![allow(missing_docs)]

use quantic_testkit::carga::{Escala, Motor, correr};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "lenta: 4 nodos; la corre el trabajo pruebas-red de CI"]
async fn carga_spam_inundacion_y_mempool_llena() {
    let m = Motor::Quantic(env!("CARGO_BIN_EXE_quanticd").into());
    println!("{}", correr(&m, Escala::corta()).await);
}
