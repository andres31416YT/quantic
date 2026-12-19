//! Carga y spam contra 4 nodos regtest efímeros en 127.0.0.1. Ver `docs/pruebas-red.md`.
//!
//! cargo run -p quantic-testkit --example carga -- quantic target/release/quanticd
//! cargo run -p quantic-testkit --example carga -- bitcoin /ruta/a/bitcoind
//!
//! Sin `--release`: ese perfil aborta en un pánico sin parar los nodos. Lo que se mide son los
//! nodos, y esos sí son de release.
//!
//! `--semilla N` cambia el plan; `--corta` corre la versión de CI.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[cfg(panic = "abort")]
compile_error!("sin --release: un pánico dejaría los nodos corriendo");

use quantic_testkit::carga::{Escala, Motor, correr};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let uso = "uso: carga quantic|bitcoin RUTA_DEL_BINARIO [--semilla N] [--corta]";
    let [motor, bin, resto @ ..] = args.as_slice() else {
        panic!("{uso}");
    };
    let motor = match motor.as_str() {
        "quantic" => Motor::Quantic(bin.clone()),
        "bitcoin" => Motor::Bitcoin(bin.clone()),
        _ => panic!("{uso}"),
    };
    let mut e = if resto.iter().any(|a| a == "--corta") {
        Escala::corta()
    } else {
        Escala::larga()
    };
    if matches!(motor, Motor::Bitcoin(_)) {
        // Sus tx son unas 35 veces más chicas y 5 MB es el tope más bajo que acepta.
        e.llena = (5, 6_000, 500);
    }
    if let Some(i) = resto.iter().position(|a| a == "--semilla") {
        e.semilla = resto.get(i + 1).expect(uso).parse().expect(uso);
    }
    println!("{e:?}\n");
    // Con Ctrl-C también se sueltan (y se paran) los nodos.
    tokio::select! {
        informe = correr(&motor, e) => println!("{informe}"),
        _ = tokio::signal::ctrl_c() => eprintln!("interrumpido"),
    }
}
