// PENDIENTE(usuario): plan de infraestructura (≥1 DNS con DNSSEC de operadores y registradores
// distintos, ≥3 IP fijas, máx. 2 por /16, ≥2 ASN). Generado por scripts/semillas-a-rust.py
// desde spec/lanzamiento/testnet/semillas.toml. NO EDITAR A MANO.
use std::net::SocketAddr;

/// Semillas DNS de testnet (dominios con DNSSEC).
pub const DNS_SEEDS: &[&str] = &[];

/// Lista fija de respaldo de testnet.
pub const FIXED_SEEDS: &[SocketAddr] = &[];
