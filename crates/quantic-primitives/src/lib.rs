//! Tipos base de Quantic. Este crate no depende de criptografía: solo define
//! estructuras y su codificación canónica. Los hashes se calculan en `quantic-crypto`.
#![forbid(unsafe_code)]

pub mod amount;
pub mod block;
pub mod encode;
pub mod hash;
pub mod tx;

pub use amount::Amount;
pub use block::{AuxPow, Block, BlockHeader};
pub use encode::{Decodable, DecodeError, Encodable};
pub use hash::{Hash32, Hash48};
pub use tx::{Extension, OutPoint, Transaction, TxIn, TxOut, Witness};
