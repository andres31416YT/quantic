//! Biblioteca de `quantic-cli`: cliente RPC, montos y cartera. El binario y las pruebas de
//! punta a punta usan el mismo código. En WebAssembly (la cartera web) solo existe lo que no
//! necesita red ni archivos: montos, cartera y la comprobación de la frase nueva.
#![forbid(unsafe_code)]

pub mod cartera;
#[cfg(not(target_family = "wasm"))]
pub mod htlc;
pub mod monto;
pub mod nueva;
#[cfg(not(target_family = "wasm"))]
pub mod rpc;
#[cfg(not(target_family = "wasm"))]
pub mod secreto;
