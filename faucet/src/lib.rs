//! Faucet web de testnet y regtest (`docs/faucet.md`). Corre fuera del nodo: le habla por RPC en
//! loopback, con un usuario limitado. Se niega a funcionar en mainnet.
#![forbid(unsafe_code)]

pub mod config;
pub mod limites;
pub mod reto;
pub mod web;

/// HMAC-SHA256 de las partes, cada una precedida por su largo.
pub(crate) fn hmac(clave: &[u8; 32], partes: &[&[u8]]) -> hmac::Hmac<sha2::Sha256> {
    use hmac::{KeyInit, Mac};
    let mut m = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(clave)
        .unwrap_or_else(|_| unreachable!("HMAC acepta cualquier clave"));
    for p in partes {
        m.update(&(p.len() as u64).to_be_bytes());
        m.update(p);
    }
    m
}
