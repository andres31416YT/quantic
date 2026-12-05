//! Contenedores de hash de tamaño fijo.
use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! fixed_hash {
    ($name:ident, $len:expr, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(#[serde(with = "hex_bytes")] pub [u8; $len]);

        impl $name {
            /// Longitud en bytes.
            pub const LEN: usize = $len;
            /// Hash con todos los bytes en cero (se usa como "sin padre" en génesis).
            pub const ZERO: Self = Self([0u8; $len]);
            /// Bytes en orden de red.
            pub fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }
            /// Construye desde un slice; falla si la longitud no coincide.
            pub fn from_slice(s: &[u8]) -> Option<Self> {
                <[u8; $len]>::try_from(s).ok().map(Self)
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), hex::encode(self.0))
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&hex::encode(self.0))
            }
        }
    };
}

fixed_hash!(
    Hash48,
    48,
    "Hash SHA3-384 (txid, id de bloque, raíces Merkle, compromisos de salida)."
);
fixed_hash!(
    Hash32,
    32,
    "Hash de 32 bytes (SHA-256d de prueba de trabajo, encabezados de Bitcoin)."
);

mod hex_bytes {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer, const N: usize>(b: &[u8; N], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(b))
    }
    pub fn deserialize<'de, D: Deserializer<'de>, const N: usize>(
        d: D,
    ) -> Result<[u8; N], D::Error> {
        let s = String::deserialize(d)?;
        let v = hex::decode(s).map_err(D::Error::custom)?;
        <[u8; N]>::try_from(v.as_slice()).map_err(|_| D::Error::custom("longitud de hash inválida"))
    }
}
