//! Reglas de consenso de Quantic. Todo lo que decide si un bloque es válido vive aquí y
//! solo aquí. Este crate no hace E/S: recibe el estado por traits y devuelve decisiones,
//! así se puede probar de forma determinista y auditar sin leer la red ni la base de datos.
#![forbid(unsafe_code)]

pub mod auxpow;
pub mod blocksize;
pub mod checkpoint;
pub mod commit_reveal;
pub mod emission;
pub mod fees;
pub mod genesis;
pub mod lanzamiento;
pub mod params;
pub mod pow;
pub mod reorg;
pub mod timelock;
pub mod validation;

pub use params::{ChainParams, Network};
pub use validation::{BlockError, UtxoView};
