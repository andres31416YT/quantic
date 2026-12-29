//! Ruta de la cartera según SLIP-0021 + SLIP-0027 (`docs/cartera.md`):
//!
//! ```text
//! m / "QTC-WALLET-v1" / moneda / cuenta / "qt-v1" / <esquema> / cambio / índice / <insumo>
//! ```
//!
//! Moneda, cuenta, cambio e índice son etiquetas enteras en decimal ASCII canónico. El esquema
//! (`"ML-DSA-87"`, `"SLH-DSA-SHA2-256s"`, `"BIP-340"`) va en un nivel propio, debajo de la cuenta
//! y del tipo de dirección y encima de los niveles que solo enumeran llaves (SLIP-0027, regla 4).
use std::fmt;

use quantic_crypto::{hash::tags, slip21::int_label};

/// Tipo de dirección: las direcciones que define el génesis. Un tipo futuro (por QIP) usa otra
/// etiqueta, así sus llaves nunca coinciden con las de este.
pub const ADDRESS_TYPE: &str = "qt-v1";
/// Tipo de moneda de todas las redes de prueba (testnet y regtest), como en BIP-44.
pub const COIN_TYPE_TEST: u32 = 1;
/// Rama de recepción (direcciones que se entregan).
pub const EXTERNAL: u32 = 0;
/// Rama de cambio (vueltos de la propia cartera).
pub const INTERNAL: u32 = 1;
/// Máximo de moneda, cuenta e índice: 2³¹ − 1.
pub const MAX_LEVEL: u32 = 0x7fff_ffff;

/// Ruta de una dirección: moneda (SLIP-0044), cuenta, rama (0 recepción, 1 cambio) e índice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WalletPath {
    coin: u32,
    account: u32,
    change: u32,
    index: u32,
}

/// Ruta inválida.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// Un valor pasa de 2³¹ − 1.
    #[error("valor de nivel fuera de rango (máximo 2³¹ − 1)")]
    OutOfRange,
    /// La rama no es 0 (recepción) ni 1 (cambio).
    #[error("la rama de cambio debe ser 0 o 1")]
    BadChange,
}

impl WalletPath {
    /// Ruta completa. Falla si algún valor pasa de 2³¹ − 1 o si `change` no es 0 ni 1.
    pub fn new(coin: u32, account: u32, change: u32, index: u32) -> Result<Self, PathError> {
        if [coin, account, index].iter().any(|v| *v > MAX_LEVEL) {
            return Err(PathError::OutOfRange);
        }
        if change != EXTERNAL && change != INTERNAL {
            return Err(PathError::BadChange);
        }
        Ok(Self {
            coin,
            account,
            change,
            index,
        })
    }
    /// Dirección de recepción `index` de la cuenta `account`.
    pub fn receive(coin: u32, account: u32, index: u32) -> Result<Self, PathError> {
        Self::new(coin, account, EXTERNAL, index)
    }
    /// Dirección de cambio `index` de la cuenta `account`.
    pub fn change(coin: u32, account: u32, index: u32) -> Result<Self, PathError> {
        Self::new(coin, account, INTERNAL, index)
    }
    /// Tipo de moneda (SLIP-0044).
    pub fn coin(&self) -> u32 {
        self.coin
    }
    /// Cuenta.
    pub fn account(&self) -> u32 {
        self.account
    }
    /// Rama: 0 recepción, 1 cambio.
    pub fn change_branch(&self) -> u32 {
        self.change
    }
    /// Índice.
    pub fn index(&self) -> u32 {
        self.index
    }
    /// Etiquetas de la ruta hasta el nodo de la llave del esquema `scheme`, sin las etiquetas de
    /// insumo (`"seed"`, `"SK.seed"`, …).
    pub fn labels(&self, scheme: &str) -> [String; 7] {
        [
            tags::WALLET.to_string(),
            int_label(self.coin),
            int_label(self.account),
            ADDRESS_TYPE.to_string(),
            scheme.to_string(),
            int_label(self.change),
            int_label(self.index),
        ]
    }
    /// La ruta del esquema `scheme` como texto, con cada etiqueta entre comillas.
    pub fn display_for(&self, scheme: &str) -> String {
        let mut s = String::from("m");
        for l in self.labels(scheme) {
            s.push_str("/\"");
            s.push_str(&l);
            s.push('"');
        }
        s
    }
}

impl fmt::Display for WalletPath {
    /// `m/"QTC-WALLET-v1"/"1364478275"/"0"/"qt-v1"/…/"0"/"0"`: el nivel del esquema queda como `…`
    /// porque una dirección usa tres esquemas.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "m/\"{}\"/\"{}\"/\"{}\"/\"{ADDRESS_TYPE}\"/…/\"{}\"/\"{}\"",
            tags::WALLET,
            self.coin,
            self.account,
            self.change,
            self.index
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn texto_de_la_ruta() {
        let p = WalletPath::new(1_364_478_275, 2, 1, 17).unwrap();
        assert_eq!(
            p.to_string(),
            "m/\"QTC-WALLET-v1\"/\"1364478275\"/\"2\"/\"qt-v1\"/…/\"1\"/\"17\""
        );
        assert_eq!(
            p.display_for("ML-DSA-87"),
            "m/\"QTC-WALLET-v1\"/\"1364478275\"/\"2\"/\"qt-v1\"/\"ML-DSA-87\"/\"1\"/\"17\""
        );
    }

    #[test]
    fn rechaza_valores_invalidos() {
        assert_eq!(WalletPath::new(1, 0, 2, 0), Err(PathError::BadChange));
        assert_eq!(
            WalletPath::new(1, 0, u32::MAX, 0),
            Err(PathError::BadChange)
        );
        assert_eq!(
            WalletPath::new(MAX_LEVEL + 1, 0, 0, 0),
            Err(PathError::OutOfRange)
        );
        assert_eq!(
            WalletPath::new(1, MAX_LEVEL + 1, 0, 0),
            Err(PathError::OutOfRange)
        );
        assert_eq!(
            WalletPath::new(1, 0, 0, MAX_LEVEL + 1),
            Err(PathError::OutOfRange)
        );
        assert!(WalletPath::new(MAX_LEVEL, MAX_LEVEL, 1, MAX_LEVEL).is_ok());
    }

    /// Ninguna etiqueta entera se genera con ceros a la izquierda ni con otro carácter que
    /// dígitos.
    #[test]
    fn etiquetas_enteras_canonicas() {
        for (c, a, ch, i) in [
            (0, 0, 0, 0),
            (1, 10, 1, 100),
            (1_364_478_275, 7, 0, 1000),
            (MAX_LEVEL, MAX_LEVEL, 1, MAX_LEVEL),
        ] {
            let l = WalletPath::new(c, a, ch, i).unwrap().labels("ML-DSA-87");
            for x in [&l[1], &l[2], &l[5], &l[6]] {
                assert!(x.bytes().all(|b| b.is_ascii_digit()), "{x}");
                assert!(x == "0" || !x.starts_with('0'), "{x}");
            }
        }
    }
}
