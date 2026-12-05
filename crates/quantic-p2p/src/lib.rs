//! Red P2P de Quantic. Transporte propio sobre TCP (no libp2p): todo el tráfico va cifrado
//! con un intercambio híbrido X25519 + ML-KEM-1024 y ChaCha20-Poly1305. No existe modo en
//! claro. Ver ADR-0004 para la elección frente a libp2p.
#![forbid(unsafe_code)]

pub mod addrman;
pub mod message;
pub mod peer;
pub mod transport;

/// Conexiones salientes mínimas (defensa contra eclipse; evaluación v2: ≥ 10).
pub const MIN_OUTBOUND: usize = 10;
/// Conexiones entrantes máximas por defecto.
pub const MAX_INBOUND: usize = 117;
/// Tamaño máximo de un mensaje (bloque de 8 MB + margen).
pub const MAX_MESSAGE_BYTES: usize = 9 * 1024 * 1024;
