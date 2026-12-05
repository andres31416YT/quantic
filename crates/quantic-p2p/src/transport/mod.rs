//! Transporte cifrado.
//!
//! Apretón de manos (1 ida y vuelta, ~3,2 KB):
//! ```text
//! iniciador → receptor : magic(4) ‖ ek_MLKEM1024(1568) ‖ pk_X25519(32)
//! receptor  → iniciador: ct_MLKEM1024(1568) ‖ pk_X25519(32)
//! ambos: ss = KEM híbrido; llaves = KMAC256(ss, "QTC-P2P-v1", rol ‖ transcript)
//! ```
//! Después, cada trama = AEAD(longitud, 4 B) ‖ AEAD(carga). La longitud también va cifrada
//! y autenticada, así un observador no distingue tipos de mensaje por tamaño de cabecera.
//! Las llaves se rotan cada 2^20 tramas.
pub mod cipher;
pub mod handshake;

pub use cipher::{FrameReader, FrameWriter};
pub use handshake::{accept, connect};
