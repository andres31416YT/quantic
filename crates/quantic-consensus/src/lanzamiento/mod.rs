//! Datos de lanzamiento de testnet y mainnet: custodios de checkpoints (S4) y semillas.
//!
//! Son **datos generados**, no lógica: el día de la ceremonia se llenan
//! `spec/lanzamiento/<red>/custodios.json` y `semillas.toml` y se corren
//! `scripts/custodios-a-rust.py` y `scripts/semillas-a-rust.py`, que validan los datos y
//! reescriben `lanzamiento/<red>/custodios.rs` y `semillas.rs`. Nada se edita a mano. Ver
//! `spec/lanzamiento/README.md` y `docs/ceremonia-genesis.md`.
//!
//! Mientras estén vacíos, `quanticd --verificar-lanzamiento` lo informa y un binario de
//! producción no arranca la red.
use quantic_crypto::mldsa;

use crate::params::CheckpointSigner;

pub mod mainnet;
pub mod testnet;
mod verificacion;

pub use verificacion::{
    Comprobacion, MAX_ATRASO_ARRANQUE_SECS, MINIMOS_SEMILLAS_MAINNET, MINIMOS_SEMILLAS_TESTNET,
    MinimosSemillas, Pendiente, UMBRAL_CUSTODIOS, comprobacion_hora_genesis,
    comprobaciones_lanzamiento, minimos_semillas, pendientes_lanzamiento,
};

/// Custodios exigidos en la ceremonia (S4: 5 de 7).
pub const CUSTODIOS_REQUERIDOS: usize = 7;

/// Largo de la llave pública SLH-DSA-SHA2-256s de un custodio, bytes.
pub const SLH_PK_LEN: usize = 2 * 32;

/// Decodifica la lista generada `(mldsa_pk hex, slh_pk hex)`.
///
/// # Panics
///
/// Si una llave no es hex o no mide lo que debe (ML-DSA-87 2 592 B, SLH-DSA-SHA2-256s 64 B).
/// Los scripts generadores ya lo validan: llegar aquí es un archivo editado a mano, y un nodo
/// con custodios mal copiados no debe arrancar.
pub fn signers(list: &[(&str, &str)]) -> Vec<CheckpointSigner> {
    list.iter()
        .enumerate()
        .map(|(i, (m, s))| {
            let decode = |what: &str, h: &str, len: usize| -> Vec<u8> {
                match hex::decode(h) {
                    Ok(v) if v.len() == len => v,
                    Ok(v) => panic!("custodio {i}: {what} mide {} B, no {len}", v.len()),
                    Err(e) => panic!("custodio {i}: {what} no es hex: {e}"),
                }
            };
            CheckpointSigner {
                mldsa_pk: decode("mldsa_pk", m, mldsa::PK_LEN),
                slh_pk: decode("slh_pk", s, SLH_PK_LEN),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use quantic_crypto::slhdsa;

    use super::*;

    #[test]
    fn largo_de_llaves() {
        assert_eq!(mldsa::PK_LEN, 2592);
        assert_eq!(SLH_PK_LEN, 2 * slhdsa::Params::Sha2_256s.n());
        let m = "ab".repeat(2592);
        let s = "cd".repeat(64);
        let v = signers(&[(&m, &s)]);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].mldsa_pk.len(), 2592);
        assert_eq!(v[0].slh_pk, vec![0xcd; 64]);
    }

    #[test]
    #[should_panic(expected = "slh_pk mide 63 B")]
    fn llave_corta_no_arranca() {
        let m = "ab".repeat(2592);
        let s = "cd".repeat(63);
        let _ = signers(&[(&m, &s)]);
    }

    /// Los datos compilados están vacíos (pendientes) o completos: nunca a medias.
    #[test]
    fn datos_compilados_vacios_o_completos() {
        for (red, custodios, sha) in [
            ("mainnet", mainnet::CUSTODIOS, mainnet::CUSTODIOS_SHA3_384),
            ("testnet", testnet::CUSTODIOS, testnet::CUSTODIOS_SHA3_384),
        ] {
            let pendiente = sha == "PENDIENTE(usuario)";
            if pendiente {
                assert!(custodios.is_empty(), "{red}: custodios sin su SHA3-384");
            } else {
                assert_eq!(custodios.len(), CUSTODIOS_REQUERIDOS, "{red}");
                assert_eq!(sha.len(), 96, "{red}: SHA3-384 en hex");
                let v = signers(custodios);
                for (i, a) in v.iter().enumerate() {
                    for b in &v[i + 1..] {
                        assert_ne!(a.mldsa_pk, b.mldsa_pk, "{red}: llave ML-DSA repetida");
                        assert_ne!(a.slh_pk, b.slh_pk, "{red}: llave SLH-DSA repetida");
                    }
                }
            }
        }
    }
}
