//! La frase y la contraseña se borran de la memoria al terminar, en `address` igual que en los
//! comandos de cartera: todos las leen con `secreto`, que las devuelve en `Zeroizing`.
#![allow(clippy::unwrap_used, missing_docs)]

use quantic_cli::secreto::{self, FuenteContrasena, FuenteFrase};
use zeroize::{ZeroizeOnDrop, Zeroizing};

fn borra_al_soltar<T: ZeroizeOnDrop>() {}

/// Si `secreto` dejara de devolver `Zeroizing`, esto no compila.
#[test]
fn frase_y_contrasena_vuelven_en_zeroizing() {
    let _: fn(&FuenteFrase) -> anyhow::Result<Zeroizing<String>> = secreto::frase;
    let _: fn(&FuenteContrasena) -> anyhow::Result<Zeroizing<String>> = secreto::contrasena;
    let _: fn(&std::path::Path) -> anyhow::Result<Zeroizing<String>> =
        secreto::leer_archivo_privado;
    borra_al_soltar::<Zeroizing<String>>();
}

/// Ningún comando lee la frase por otro lado: `main.rs` no lee el entorno y `address`, como
/// los comandos de cartera, la lee con `FraseArgs::leer` (que usa `secreto`). Antes `address`
/// la guardaba en un `String` que no se borraba.
#[test]
fn address_y_la_cartera_leen_la_frase_con_secreto() {
    let main = include_str!("../src/main.rs");
    // Del entorno, main.rs solo mira si QUANTIC_RPC_TOKEN está definida (para avisar que se
    // ignora); nunca lee un valor.
    assert_eq!(
        main.matches("env::var").count(),
        main.matches("env::var_os(\"QUANTIC_RPC_TOKEN\").is_some()")
            .count(),
        "main.rs lee el entorno directamente"
    );
    assert!(
        !main.contains("QUANTIC_MNEMONIC\")"),
        "main.rs lee QUANTIC_MNEMONIC directamente"
    );
    let address = &main[main.find("Cmd::Address {").unwrap()..];
    let address = &address[..address.find("Cmd::Saldo").unwrap()];
    assert!(
        address.contains("s.leer()?"),
        "address no usa FraseArgs::leer"
    );
    assert!(
        main.contains("args.s.leer()?"),
        "la cartera no usa FraseArgs::leer"
    );
    let leer = &main[main.find("fn leer(&self)").unwrap()..];
    assert!(
        leer[..400].contains("secreto::frase(") && leer[..400].contains("secreto::contrasena(")
    );
}
