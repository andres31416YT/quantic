//! Reglas de gasto de Quantic. No hay lenguaje de script general: cada salida compromete
//! un árbol Merkle de **hojas** tipadas y versionadas. Menos superficie de ataque que un
//! intérprete, y las versiones nuevas (Falcon-1024, GHOSTDAG, STARK) entran por soft fork.
#![forbid(unsafe_code)]

pub mod leaf;
pub mod sighash;
pub mod verify;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_policy;

pub use leaf::{Leaf, LeafVersion};
pub use verify::{ScriptError, ScriptFlags, verify_input};
