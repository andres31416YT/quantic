//! Ruta de derivación estilo BIP-44, solo con niveles endurecidos:
//! `m / 44' / tipo de moneda' / cuenta' / cambio' / índice'`.
//!
//! Sigue la estructura de BIP-44 (propósito, tipo de moneda de SLIP-0044, cuenta, rama externa o
//! de cambio, índice), pero cada nivel es endurecido y se deriva con KMAC256 (`kdf::child`), sin
//! BIP-32 ni secp256k1. Detalle y vectores en `docs/cartera.md`.
use std::{fmt, str::FromStr};

use quantic_crypto::kdf::HARDENED;

/// Propósito BIP-44.
pub const PURPOSE: u32 = 44;
/// Tipo de moneda de todas las redes de prueba (testnet y regtest), como en BIP-44.
pub const COIN_TYPE_TEST: u32 = 1;
/// Rama de recepción (direcciones que se entregan).
pub const EXTERNAL: u32 = 0;
/// Rama de cambio (vueltos de la propia cartera).
pub const INTERNAL: u32 = 1;

/// Ruta `m/44'/coin'/account'/change'/index'`. Los valores se guardan sin el bit de
/// endurecimiento; todos son menores que 2³¹ y `change` es 0 o 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Bip44Path {
    coin_type: u32,
    account: u32,
    change: u32,
    index: u32,
}

/// Ruta inválida.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// Un valor no cabe en 31 bits.
    #[error("valor de nivel fuera de rango (máximo 2³¹ − 1)")]
    OutOfRange,
    /// La rama no es 0 (recepción) ni 1 (cambio).
    #[error("la rama de cambio debe ser 0 o 1")]
    BadChange,
    /// El texto no es `m/44'/a'/b'/c'/d'`.
    #[error("ruta mal formada: se espera m/44'/moneda'/cuenta'/cambio'/índice', todo endurecido")]
    Syntax,
}

impl Bip44Path {
    /// Ruta completa. Falla si algún valor no cabe en 31 bits o si `change` no es 0 ni 1.
    pub fn new(coin_type: u32, account: u32, change: u32, index: u32) -> Result<Self, PathError> {
        if [coin_type, account, change, index]
            .iter()
            .any(|v| v & HARDENED != 0)
        {
            return Err(PathError::OutOfRange);
        }
        if change != EXTERNAL && change != INTERNAL {
            return Err(PathError::BadChange);
        }
        Ok(Self {
            coin_type,
            account,
            change,
            index,
        })
    }
    /// Dirección de recepción `index` de la cuenta `account`.
    pub fn receive(coin_type: u32, account: u32, index: u32) -> Result<Self, PathError> {
        Self::new(coin_type, account, EXTERNAL, index)
    }
    /// Dirección de cambio `index` de la cuenta `account`.
    pub fn change(coin_type: u32, account: u32, index: u32) -> Result<Self, PathError> {
        Self::new(coin_type, account, INTERNAL, index)
    }
    /// Tipo de moneda (SLIP-0044).
    pub fn coin_type(&self) -> u32 {
        self.coin_type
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
    /// Los cinco niveles, ya endurecidos, en el orden en que se derivan.
    pub fn levels(&self) -> [u32; 5] {
        [
            PURPOSE,
            self.coin_type,
            self.account,
            self.change,
            self.index,
        ]
        .map(|v| v | HARDENED)
    }
}

impl fmt::Display for Bip44Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "m/{PURPOSE}'/{}'/{}'/{}'/{}'",
            self.coin_type, self.account, self.change, self.index
        )
    }
}

impl FromStr for Bip44Path {
    type Err = PathError;

    /// Lee `m/44'/moneda'/cuenta'/cambio'/índice'`. Acepta `'` o `h` como marca de endurecido y
    /// rechaza cualquier nivel sin ella, ceros a la izquierda y signos.
    fn from_str(s: &str) -> Result<Self, PathError> {
        let mut parts = s.split('/');
        if parts.next() != Some("m") {
            return Err(PathError::Syntax);
        }
        let mut v = [0u32; 5];
        let mut n = 0;
        for p in parts {
            let digits = p
                .strip_suffix('\'')
                .or_else(|| p.strip_suffix('h'))
                .ok_or(PathError::Syntax)?;
            let ok = !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && (digits == "0" || !digits.starts_with('0'));
            if !ok || n == v.len() {
                return Err(PathError::Syntax);
            }
            let x: u32 = digits.parse().map_err(|_| PathError::OutOfRange)?;
            v[n] = x;
            n += 1;
        }
        if n != v.len() || v[0] != PURPOSE {
            return Err(PathError::Syntax);
        }
        Self::new(v[1], v[2], v[3], v[4])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn texto_ida_y_vuelta() {
        let p = Bip44Path::new(9733, 2, 1, 17).unwrap();
        assert_eq!(p.to_string(), "m/44'/9733'/2'/1'/17'");
        assert_eq!("m/44'/9733'/2'/1'/17'".parse::<Bip44Path>().unwrap(), p);
        assert_eq!("m/44h/9733h/2h/1h/17h".parse::<Bip44Path>().unwrap(), p);
        assert_eq!(
            p.levels(),
            [
                44 | HARDENED,
                9733 | HARDENED,
                2 | HARDENED,
                1 | HARDENED,
                17 | HARDENED
            ]
        );
    }

    #[test]
    fn rechaza_rutas_invalidas() {
        for s in [
            "",
            "m",
            "M/44'/1'/0'/0'/0'",
            "m/44'/1'/0'/0'",             // falta un nivel
            "m/44'/1'/0'/0'/0'/0'",       // sobra uno
            "m/44'/1'/0'/0'/0",           // nivel sin endurecer
            "m/44/1'/0'/0'/0'",           // propósito sin endurecer
            "m/49'/1'/0'/0'/0'",          // otro propósito
            "m/44'/1'/0'/2'/0'",          // rama 2
            "m/44'/1'/00'/0'/0'",         // cero a la izquierda
            "m/44'/+1'/0'/0'/0'",         // signo
            "m/44'/1'/0'/0'/2147483648'", // 2³¹
            "m/44'/1'/0'/0'/99999999999'",
            "m/44'/1'/0'/0'/'",
            "m//1'/0'/0'/0'",
        ] {
            assert!(s.parse::<Bip44Path>().is_err(), "{s:?}");
        }
        assert_eq!(
            Bip44Path::new(HARDENED, 0, 0, 0),
            Err(PathError::OutOfRange)
        );
        assert_eq!(Bip44Path::new(1, 0, 2, 0), Err(PathError::BadChange));
        assert!(Bip44Path::new(1, HARDENED - 1, 1, HARDENED - 1).is_ok());
    }
}
