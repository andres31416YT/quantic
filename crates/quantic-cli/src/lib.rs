//! Biblioteca de `quantic-cli`: cliente RPC, montos y cartera. El binario y las pruebas de
//! punta a punta usan el mismo código.
#![forbid(unsafe_code)]

pub mod cartera;
pub mod htlc;
pub mod monto;
pub mod nueva;
pub mod rpc;
pub mod secreto;
