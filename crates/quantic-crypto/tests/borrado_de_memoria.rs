//! Cada tipo que guarda una llave secreta la borra de la memoria al soltarse
//! (`ZeroizeOnDrop`). Es una comprobación en tiempo de compilación: si una biblioteca pierde la
//! opción `zeroize` (por ejemplo, al actualizarla) o un tipo nuevo no borra, esto no compila.
#![allow(missing_docs)]

use zeroize::ZeroizeOnDrop;

fn borra_al_soltar<T: ZeroizeOnDrop>() {}

#[test]
fn llaves_de_las_bibliotecas() {
    // `ml-dsa` con `zeroize`: semilla y llave expandida (s1, s2, t0, K…).
    borra_al_soltar::<ml_dsa::SigningKey<ml_dsa::MlDsa87>>();
    borra_al_soltar::<ml_dsa::ExpandedSigningKey<ml_dsa::MlDsa87>>();
    // `slh-dsa` con `zeroize`: SK.seed y SK.prf.
    borra_al_soltar::<slh_dsa::SigningKey<slh_dsa::Sha2_256s>>();
    borra_al_soltar::<slh_dsa::SigningKey<slh_dsa::Sha2_192s>>();
    // `k256`: el escalar Schnorr.
    borra_al_soltar::<k256::schnorr::SigningKey>();
}

#[test]
fn llaves_de_quantic() {
    borra_al_soltar::<quantic_crypto::mldsa::SecretKey>();
    borra_al_soltar::<quantic_crypto::schnorr::SecretKey>();
    borra_al_soltar::<quantic_crypto::hybrid::SecretKey>();
    borra_al_soltar::<quantic_crypto::slip21::Node>();
}
