//! Semilla y derivación.
//!
//! `semilla BIP-39 (24 palabras) → PBKDF2 → 64 B → master = KMAC256(·, "master")`
//! y, para cada índice `i`, tres materiales independientes:
//! `KMAC256(master, "schnorr"|"mldsa"|"slhdsa", cuenta ‖ i)`.
//! Toda derivación es endurecida; no hay xpub.
use bip39::{Language, Mnemonic};
use quantic_crypto::{CryptoError, hybrid, kdf, mldsa, rng, schnorr, slhdsa};
use quantic_script::Leaf;
use zeroize::Zeroizing;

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
        let master = kdf::kmac256::<64>(&seed[..], b"Quantic wallet v1", b"master");
        Ok(Self { master })
    }

    /// Llaves del índice `index` de la cuenta `account`.
    pub fn keys(
        &self,
        account: u32,
        index: u32,
        slh_params: slhdsa::Params,
    ) -> Result<AccountKeys, WalletError> {
        let path = [account, index];
        let s = kdf::derive::<32>(&self.master[..], "schnorr", &path);
        let m = kdf::derive::<32>(&self.master[..], "mldsa", &path);
        let slh_seed = kdf::derive::<96>(&self.master[..], "slhdsa", &path);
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
