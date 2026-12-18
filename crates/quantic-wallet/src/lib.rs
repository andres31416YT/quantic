//! Cartera de referencia. Una sola semilla de 24 palabras (256 bits de entropía) respalda
//! todas las llaves: Schnorr, ML-DSA-87 y SLH-DSA de recuperación.
#![forbid(unsafe_code)]

pub mod address;
pub mod builder;
pub mod keys;
pub mod path;
pub mod policy;
pub mod qpsbt;

pub use keys::{AccountKeys, Wallet, WalletError};
pub use path::{PathError, WalletPath};
