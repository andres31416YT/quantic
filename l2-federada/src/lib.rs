//! Prototipo de la L2 federada de `docs/l2/federada.md`.
//!
//! **Solo un prototipo:** estado en memoria, transacciones, armado y verificación de lotes, y sus
//! raíces. No hay puente con la cadena base, ni fondos, ni servicio en red. Lo que haría falta
//! saber de la cadena base (cuántas confirmaciones tiene el barrido de un depósito) llega por el
//! trait [`CadenaBase`], que en las pruebas es una tabla en memoria.
//!
//! Nada de esto es consenso. Las etiquetas `QTC-L2-*` nuevas viven aquí y no en el registro del
//! nodo (decisión D6 del diseño).
#![forbid(unsafe_code)]

pub mod codigo;
pub mod estado;
pub mod lote;
pub mod merkle;
pub mod puente;
pub mod tx;

pub use estado::{
    CONFIRMACIONES_DEPOSITO, CONFIRMACIONES_MIN, CadenaBase, ConfigError, Configuracion, Cuenta,
    Estado, MAX_REORG,
};
pub use lote::{EncabezadoLote, Lote, LoteError};
pub use tx::{Firmada, Tx, TxError};

/// Etiquetas de hash de la L2 (SHA3-384 con `tagged`, salvo la del lote, que es la de siempre).
pub mod etiquetas {
    /// Hoja de una cuenta del estado.
    pub const CUENTA: &str = "QTC-L2-ACCOUNT-v1";
    /// Hoja de configuración del estado.
    pub const CONFIG: &str = "QTC-L2-CONFIG-v1";
    /// Hoja de un depósito ya acreditado.
    pub const DEPOSITO: &str = "QTC-L2-DEPOSIT-v1";
    /// Nodo interno de los árboles de Merkle de la L2.
    pub const NODO: &str = "QTC-L2-NODE-v1";
    /// Árbol vacío.
    pub const VACIO: &str = "QTC-L2-EMPTY-v1";
    /// Mensaje que firma una transacción.
    pub const FIRMA: &str = "QTC-L2-TX-v1";
    /// Hoja de una transacción en el árbol de transacciones del lote.
    pub const TXID: &str = "QTC-L2-TXID-v1";
    /// Las de arriba, para comprobar que tienen el formato y no se repiten.
    pub const TODAS: &[&str] = &[CUENTA, CONFIG, DEPOSITO, NODO, VACIO, FIRMA, TXID];
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use quantic_crypto::hash::tags;

    use super::etiquetas::TODAS;

    #[test]
    fn etiquetas_con_formato_y_sin_choques() {
        let mut vistas: HashSet<&str> = tags::ALL.iter().copied().collect();
        for t in TODAS {
            assert!(tags::well_formed(t), "{t}");
            assert!(vistas.insert(t), "{t} repetida o ya usada por el nodo");
        }
    }
}
