//! Red P2P de Quantic. Transporte propio sobre TCP (no libp2p): todo el tráfico va cifrado
//! con un intercambio híbrido X25519 + ML-KEM-1024 y ChaCha20-Poly1305. No existe modo en
//! claro. Ver ADR-0004 para la elección frente a libp2p.
#![forbid(unsafe_code)]

pub mod addrman;
pub mod banman;
pub mod bootstrap;
pub mod compact;
pub mod connman;
#[cfg(feature = "dns")]
pub mod dns;
pub mod inbound;
pub mod limiter;
pub mod message;
pub mod peer;
pub mod store;
pub mod transport;

/// Conexiones salientes mínimas (defensa contra eclipse; evaluación v2: ≥ 10).
pub const MIN_OUTBOUND: usize = 10;
/// Conexiones entrantes máximas por defecto.
pub const MAX_INBOUND: usize = 117;
/// Tamaño máximo de un mensaje (bloque de 8 MB + margen).
pub const MAX_MESSAGE_BYTES: usize = 9 * 1024 * 1024;

/// Máximo de direcciones en un mensaje `addr`.
pub const MAX_ADDR: usize = 1_000;
/// Máximo de entradas en `inv`, `getdata` y `notfound`.
pub const MAX_INV: usize = 50_000;
/// Máximo de encabezados en un mensaje `headers`.
pub const MAX_HEADERS: usize = 2_000;
/// Máximo de hashes en el localizador de `getheaders`.
pub const MAX_LOCATOR: usize = 101;
