//! Semilla y derivación.
//!
//! `frase BIP-39 (24 palabras) → PBKDF2 → semilla de 64 B → raíz = KMAC256(semilla)`; después,
//! un paso KMAC256 por nivel de la ruta `m/44'/moneda'/cuenta'/cambio'/índice'` ([`Bip44Path`]),
//! y del nodo hoja tres materiales independientes: Schnorr, ML-DSA y SLH-DSA.
//! Toda derivación es endurecida; no hay xpub. Detalle y vectores en `docs/cartera.md`.
use bip39::{Language, Mnemonic};
use quantic_crypto::{CryptoError, hybrid, kdf, mldsa, rng, schnorr, slhdsa};
use quantic_script::Leaf;
use zeroize::Zeroizing;

use crate::path::Bip44Path;

/// Cartera desde semilla.
pub struct Wallet {
    master: Zeroizing<[u8; 64]>,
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
    /// Genera una frase nueva de 24 palabras con entropía del sistema.
    pub fn generate() -> Result<(Self, String), WalletError> {
        let entropy = Zeroizing::new(rng::array::<32>()?);
        let m = Mnemonic::from_entropy_in(Language::English, &entropy[..])
            .map_err(|_| WalletError::BadMnemonic)?;
        let phrase = m.to_string();
        Ok((Self::from_mnemonic(&phrase, "")?, phrase))
    }

    /// Restaura desde la frase (exige 24 palabras) y una contraseña opcional.
    pub fn from_mnemonic(phrase: &str, passphrase: &str) -> Result<Self, WalletError> {
        let m =
            Mnemonic::parse_in(Language::English, phrase).map_err(|_| WalletError::BadMnemonic)?;
        if m.word_count() != 24 {
            return Err(WalletError::BadMnemonic);
        }
        let seed = Zeroizing::new(m.to_seed(passphrase));
        let master = kdf::wallet_master(&seed[..]);
        Ok(Self { master })
    }

    /// Nodo secreto de la ruta: un paso KMAC256 endurecido por nivel.
    fn node(&self, path: &Bip44Path) -> Result<Zeroizing<[u8; 64]>, WalletError> {
        let mut node = self.master.clone();
        for level in path.levels() {
            // `levels()` siempre devuelve niveles endurecidos; si no, error y nunca un nivel
            // salteado en silencio.
            node = kdf::child(&node, level).ok_or(crate::path::PathError::OutOfRange)?;
        }
        Ok(node)
    }

    /// Llaves de la ruta `path` (`m/44'/moneda'/cuenta'/cambio'/índice'`).
    pub fn keys(
        &self,
        path: &Bip44Path,
        slh_params: slhdsa::Params,
    ) -> Result<AccountKeys, WalletError> {
        let node = self.node(path)?;
        let s = kdf::leaf_key::<32>(&node, "schnorr");
        let m = kdf::leaf_key::<32>(&node, "mldsa");
        let slh_seed = kdf::leaf_key::<96>(&node, "slhdsa");
        let slh_pk = slhdsa::public_from_seed(slh_params, &slh_seed);
        Ok(AccountKeys {
            hybrid: hybrid::SecretKey {
                schnorr: schnorr::SecretKey::from_bytes(&s)?,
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
