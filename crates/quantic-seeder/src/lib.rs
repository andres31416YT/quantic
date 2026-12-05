//! Sembrador DNS de Quantic.
//!
//! Rastrea la red con el mismo código P2P del nodo (transporte híbrido obligatorio, mismos topes
//! y mismo apretón de manos), lleva la disponibilidad de cada nodo en cinco ventanas
//! (2 h, 8 h, 1 d, 1 sem, 1 mes) y sirve los nodos buenos como registros A/AAAA de una zona
//! firmada con DNSSEC: hasta 25 por respuesta, como mucho 2 por grupo de red (/16 en IPv4,
//! /32 en IPv6), TTL 60 s y selección al azar renovada en cada refresco.
#![forbid(unsafe_code)]

pub mod config;
pub mod crawler;
pub mod db;
pub mod stats;
pub mod zone;
