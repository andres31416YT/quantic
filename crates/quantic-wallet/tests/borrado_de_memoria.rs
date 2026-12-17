//! La frase, la semilla y las llaves de la cartera se borran de la memoria al soltarse.
#![allow(clippy::unwrap_used, missing_docs)]

use quantic_wallet::{AccountKeys, Wallet, WalletPath};
use zeroize::{ZeroizeOnDrop, Zeroizing};

fn borra_al_soltar<T: ZeroizeOnDrop>() {}

#[test]
fn tipos_con_secretos() {
    // `bip39` con `zeroize`: la frase parseada.
    borra_al_soltar::<bip39::Mnemonic>();
    borra_al_soltar::<Wallet>();
    borra_al_soltar::<AccountKeys>();
    borra_al_soltar::<Zeroizing<String>>();
    // `generate` devuelve la frase en `Zeroizing` (si no, esto no compila).
    let (_, frase): (Wallet, Zeroizing<String>) = Wallet::generate().unwrap();
    assert_eq!(frase.split_whitespace().count(), 24);
}

/// La contraseña se sigue normalizando en NFKD (BIP-39) después de pasar a una copia propia que
/// se borra: «é» compuesta y «e» + acento combinado dan la misma cartera.
#[test]
fn la_contrasena_se_normaliza_en_nfkd() {
    let frase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                 abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                 abandon abandon abandon abandon abandon art";
    let ruta = WalletPath::receive(1, 0, 0).unwrap();
    let p = quantic_crypto::slhdsa::Params::Sha2_256s;
    let c = |pass: &str| {
        quantic_wallet::builder::commitment(
            &Wallet::from_mnemonic(frase, pass)
                .unwrap()
                .keys(&ruta, p)
                .unwrap(),
        )
    };
    assert_eq!(c("caf\u{e9}"), c("cafe\u{301}"));
    assert_ne!(c("caf\u{e9}"), c("cafe"));
}
