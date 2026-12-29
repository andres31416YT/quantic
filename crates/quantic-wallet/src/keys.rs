//! Semilla y derivación: SLIP-0021 + SLIP-0027 (`docs/cartera.md`).
//!
//! `frase BIP-39 (24 palabras) → PBKDF2 → semilla de 64 B → m = SLIP-0021(semilla)`; cada
//! insumo de la generación de llaves es `Key(N)[0:largo]` del nodo de su ruta:
//!
//! ```text
//! m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/"ML-DSA-87"/cambio/índice/"seed"
//! m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/"SLH-DSA-SHA2-256s"/cambio/índice/"SK.seed"|"SK.prf"|"PK.seed"
//! m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/"BIP-340"/cambio/índice/"sk"/intento   (extensión de Quantic)
//! ```
//!
//! Toda derivación es endurecida; no hay derivación pública ni xpub.
use std::borrow::Cow;

use bip39::{Language, Mnemonic};
use quantic_crypto::{
    CryptoError, hybrid, mldsa, rng, schnorr, slhdsa,
    slip21::{Node, int_label},
};
use quantic_script::Leaf;
use zeroize::Zeroizing;

use crate::path::WalletPath;

/// Etiqueta de esquema de ML-DSA-87 (registro de SLIP-0027).
pub const SCHEME_MLDSA87: &str = "ML-DSA-87";
/// Etiqueta de la llave Schnorr BIP-340. No está en el registro de SLIP-0027: extensión propia
/// de Quantic, con la misma derivación (`docs/cartera.md`).
pub const SCHEME_BIP340: &str = "BIP-340";
/// Intentos de la llave Schnorr antes de rendirse. Cada intento falla con probabilidad ~2⁻¹²⁸.
pub const SCHNORR_MAX_ATTEMPTS: u32 = 256;

/// Etiqueta de esquema SLH-DSA de SLIP-0027 para un conjunto de parámetros.
pub fn slh_scheme(p: slhdsa::Params) -> &'static str {
    match p {
        slhdsa::Params::Sha2_192s => "SLH-DSA-SHA2-192s",
        slhdsa::Params::Sha2_256s => "SLH-DSA-SHA2-256s",
    }
}

/// Primera llave Schnorr válida entre los candidatos `"0"`, `"1"`, …: un candidato que, como
/// entero big-endian, es 0 o ≥ n de secp256k1 se descarta y se pasa al siguiente. Devuelve la
/// llave y el intento usado.
pub fn schnorr_from_candidates(
    mut candidate: impl FnMut(u32) -> Zeroizing<[u8; 32]>,
) -> Result<(schnorr::SecretKey, u32), WalletError> {
    for attempt in 0..SCHNORR_MAX_ATTEMPTS {
        if let Ok(k) = schnorr::SecretKey::from_bytes(&candidate(attempt)) {
            return Ok((k, attempt));
        }
    }
    Err(CryptoError::InvalidKey.into())
}

/// Copia en NFKD (la normalización de BIP-39) que se borra al soltarla. `bip39` normaliza en un
/// `String` propio que no se borra; así no queda ninguna copia sin borrar.
fn nfkd(s: &str) -> Zeroizing<String> {
    let mut cow = Cow::Borrowed(s);
    Mnemonic::normalize_utf8_cow(&mut cow);
    Zeroizing::new(cow.into_owned())
}

/// Cartera desde semilla.
pub struct Wallet {
    master: Node,
}

/// Llaves de una dirección.
pub struct AccountKeys {
    /// Llave híbrida (hoja A).
    pub hybrid: hybrid::SecretKey,
    /// Material SLH-DSA (hoja B).
    pub slh_seed: Zeroizing<[u8; 96]>,
    /// Parámetros de recuperación.
    pub slh_params: slhdsa::Params,
    /// Llave pública SLH-DSA, derivada una sola vez: generarla es lento por diseño y antes se
    /// rehacía en cada firma y en cada cálculo de la dirección.
    slh_pk: Vec<u8>,
}

// La llave híbrida y la semilla SLH-DSA se borran al soltarse (`slh_pk` es pública).
impl zeroize::ZeroizeOnDrop for AccountKeys {}
// El nodo maestro SLIP-0021 se borra al soltarse.
impl zeroize::ZeroizeOnDrop for Wallet {}

/// Error de cartera.
#[derive(Debug, thiserror::Error)]
pub enum WalletError {
    /// Frase inválida.
    #[error("frase de recuperación inválida")]
    BadMnemonic,
    /// Cripto.
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    /// Ruta inválida.
    #[error(transparent)]
    Path(#[from] crate::path::PathError),
}

impl Wallet {
    /// Genera una frase nueva de 24 palabras con entropía del sistema. La frase vuelve en
    /// [`Zeroizing`]: se borra de la memoria al soltarla.
    pub fn generate() -> Result<(Self, Zeroizing<String>), WalletError> {
        let entropy = Zeroizing::new(rng::array::<32>()?);
        let m = Mnemonic::from_entropy_in(Language::English, &entropy[..])
            .map_err(|_| WalletError::BadMnemonic)?;
        let phrase = Zeroizing::new(m.to_string());
        Ok((Self::from_mnemonic(&phrase, "")?, phrase))
    }

    /// Restaura desde la frase (exige 24 palabras) y una contraseña opcional. Las copias
    /// normalizadas (NFKD, BIP-39) de la frase y la contraseña se borran al terminar.
    pub fn from_mnemonic(phrase: &str, passphrase: &str) -> Result<Self, WalletError> {
        let phrase = nfkd(phrase);
        let m = Mnemonic::parse_in_normalized(Language::English, &phrase)
            .map_err(|_| WalletError::BadMnemonic)?;
        if m.word_count() != 24 {
            return Err(WalletError::BadMnemonic);
        }
        let seed = Zeroizing::new(m.to_seed_normalized(&nfkd(passphrase)));
        Ok(Self {
            master: Node::master(&seed[..]),
        })
    }

    /// Nodo de la llave del esquema `scheme` en la ruta `path` (sin las etiquetas de insumo).
    fn scheme_node(&self, path: &WalletPath, scheme: &str) -> Node {
        self.master.path(&path.labels(scheme))
    }

    /// Insumo ML-DSA-87: la semilla ξ (32 B) de `ML-DSA.KeyGen_internal` (FIPS 204, alg. 6).
    pub fn mldsa_seed(&self, path: &WalletPath) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(*self.scheme_node(path, SCHEME_MLDSA87).child(b"seed").key())
    }

    /// Insumos SLH-DSA (FIPS 205, alg. 18) en el formato de `slhdsa`: `SK.seed ‖ SK.prf ‖
    /// PK.seed`, `n` bytes cada uno (32 en SHA2-256s, 24 en SHA2-192s), y ceros después.
    pub fn slh_seed(&self, path: &WalletPath, p: slhdsa::Params) -> Zeroizing<[u8; 96]> {
        let node = self.scheme_node(path, slh_scheme(p));
        let n = p.n();
        let mut out = Zeroizing::new([0u8; 96]);
        for (chunk, label) in out
            .chunks_mut(n)
            .zip([&b"SK.seed"[..], b"SK.prf", b"PK.seed"])
        {
            chunk.copy_from_slice(&node.child(label).key()[..n]);
        }
        out
    }

    /// Llave Schnorr BIP-340 y el intento usado (extensión de Quantic, `docs/cartera.md`).
    pub fn schnorr_key(&self, path: &WalletPath) -> Result<(schnorr::SecretKey, u32), WalletError> {
        let sk = self.scheme_node(path, SCHEME_BIP340).child(b"sk");
        schnorr_from_candidates(|i| Zeroizing::new(*sk.child(int_label(i).as_bytes()).key()))
    }

    /// Llaves de la dirección `path`.
    pub fn keys(
        &self,
        path: &WalletPath,
        slh_params: slhdsa::Params,
    ) -> Result<AccountKeys, WalletError> {
        let m = self.mldsa_seed(path);
        let slh_seed = self.slh_seed(path, slh_params);
        let slh_pk = slhdsa::public_from_seed(slh_params, &slh_seed);
        let (schnorr, _) = self.schnorr_key(path)?;
        Ok(AccountKeys {
            hybrid: hybrid::SecretKey {
                schnorr,
                mldsa: mldsa::SecretKey::from_seed(&m),
            },
            slh_seed,
            slh_params,
            slh_pk,
        })
    }
}

impl AccountKeys {
    /// Hoja A (normal).
    pub fn leaf_a(&self) -> Leaf {
        Leaf::Hybrid(self.hybrid.public())
    }
    /// Hoja B (recuperación).
    pub fn leaf_b(&self) -> Leaf {
        Leaf::Recovery {
            params: self.slh_params,
            pk: self.slh_pk.clone(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const FRASE: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                         abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                         abandon abandon abandon abandon abandon art";

    /// Orden del grupo de secp256k1.
    const N: [u8; 32] = [
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xfe, 0xba, 0xae, 0xdc, 0xe6, 0xaf, 0x48, 0xa0, 0x3b, 0xbf, 0xd2, 0x5e, 0x8c, 0xd0, 0x36,
        0x41, 0x41,
    ];

    /// Reintento de Schnorr con un nodo simulado: 0, n y 2²⁵⁶ − 1 se descartan; gana el cuarto
    /// candidato. Un candidato real inválido tiene probabilidad ~2⁻¹²⁸.
    #[test]
    fn schnorr_reintenta_con_candidatos_invalidos() {
        let valido = [7u8; 32];
        let (k, intento) = schnorr_from_candidates(|i| {
            Zeroizing::new(match i {
                0 => [0u8; 32],
                1 => N,
                2 => [0xff; 32],
                _ => valido,
            })
        })
        .unwrap();
        assert_eq!(intento, 3);
        assert_eq!(
            k.public(),
            schnorr::SecretKey::from_bytes(&valido).unwrap().public()
        );
        // n − 1 es válida.
        let mut n1 = N;
        n1[31] -= 1;
        assert_eq!(
            schnorr_from_candidates(|_| Zeroizing::new(n1)).unwrap().1,
            0
        );
        // Sin ningún candidato válido: error, nunca una llave inválida.
        assert!(schnorr_from_candidates(|_| Zeroizing::new([0u8; 32])).is_err());
    }

    /// Misma ruta con otro esquema da otro insumo: nunca se comparte material entre esquemas.
    #[test]
    fn esquemas_distintos_dan_insumos_distintos() {
        let w = Wallet::from_mnemonic(FRASE, "").unwrap();
        let p = WalletPath::receive(1_364_478_275, 0, 0).unwrap();
        let ml = w.mldsa_seed(&p);
        let slh256 = w.slh_seed(&p, slhdsa::Params::Sha2_256s);
        let slh192 = w.slh_seed(&p, slhdsa::Params::Sha2_192s);
        let sk = w.scheme_node(&p, SCHEME_BIP340).child(b"sk").child(b"0");
        let mut vistos = vec![ml.to_vec(), sk.key().to_vec()];
        vistos.extend(slh256.chunks(32).map(<[u8]>::to_vec));
        vistos.extend(slh192[..72].chunks(24).map(<[u8]>::to_vec));
        for (i, a) in vistos.iter().enumerate() {
            for b in &vistos[i + 1..] {
                assert_ne!(a[..24], b[..24]);
            }
        }
        // Rama de cambio, otra cuenta y otra moneda también cambian el insumo.
        for q in [
            WalletPath::change(1_364_478_275, 0, 0).unwrap(),
            WalletPath::receive(1_364_478_275, 1, 0).unwrap(),
            WalletPath::receive(1, 0, 0).unwrap(),
            WalletPath::receive(1_364_478_275, 0, 1).unwrap(),
        ] {
            assert_ne!(w.mldsa_seed(&q)[..], ml[..]);
        }
    }
}
