//! Cartera de referencia. Una sola semilla de 24 palabras (256 bits de entropía) respalda
//! todas las llaves: Schnorr, ML-DSA-87 y SLH-DSA de recuperación.
#![forbid(unsafe_code)]

/// Aviso que el nodo y la CLI muestran por stderr cuando la red es testnet.
pub const AVISO_TESTNET: &str = "AVISO: esto es TESTNET, una red de pruebas. Sus monedas NO TIENEN VALOR y la red puede reiniciarse sin conservarlas.";

pub mod address;
pub mod builder;
pub mod keys;
pub mod path;
pub mod policy;
pub mod qpsbt;

pub use keys::{AccountKeys, Wallet, WalletError};
pub use path::{PathError, WalletPath};
