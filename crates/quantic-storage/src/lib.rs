//! Almacenamiento. Todo el estado persistente pasa por el trait [`KvStore`], con escrituras
//! **atómicas por lotes**: un bloque se aplica entero o no se aplica (nunca a medias tras un
//! corte de luz).
#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use parking_lot::RwLock;
use thiserror::Error;

#[cfg(feature = "rocksdb")]
pub mod rocks;

/// Familias de columnas (espacios de claves).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Column {
    /// id → encabezado + metadatos de índice (altura, trabajo, estado, visto por primera vez).
    Headers,
    /// id → bloque completo (se borra al podar).
    Blocks,
    /// id → datos para deshacer el bloque (monedas gastadas).
    Undo,
    /// outpoint → moneda no gastada.
    Utxo,
    /// commit (48 B) → altura (commit-reveal).
    Commits,
    /// altura → checkpoint firmado.
    Checkpoints,
    /// claves sueltas: punta de la cadena, versión del esquema, modo seguro.
    Meta,
    /// id → AuxPoW del bloque (para servir `headers` sin leer bloques enteros).
    AuxPow,
}

impl Column {
    /// Todas las columnas.
    pub const ALL: [Column; 8] = [
        Column::Headers,
        Column::Blocks,
        Column::Undo,
        Column::Utxo,
        Column::Commits,
        Column::Checkpoints,
        Column::Meta,
        Column::AuxPow,
    ];
    /// Nombre en disco.
    pub fn name(self) -> &'static str {
        match self {
            Column::Headers => "headers",
            Column::Blocks => "blocks",
            Column::Undo => "undo",
            Column::Utxo => "utxo",
            Column::Commits => "commits",
            Column::Checkpoints => "checkpoints",
            Column::Meta => "meta",
            Column::AuxPow => "auxpow",
        }
    }
}

/// Operación de un lote.
#[derive(Clone, Debug)]
pub enum Op {
    /// Escribir.
    Put(Column, Vec<u8>, Vec<u8>),
    /// Borrar.
    Delete(Column, Vec<u8>),
}

/// Error de almacenamiento.
#[derive(Debug, Error)]
pub enum StorageError {
    /// Error del motor.
    #[error("almacenamiento: {0}")]
    Backend(String),
}

/// Almacén clave-valor.
pub trait KvStore: Send + Sync {
    /// Lee una clave.
    fn get(&self, col: Column, key: &[u8]) -> Result<Option<Vec<u8>>, StorageError>;
    /// Aplica un lote de forma atómica.
    fn write(&self, batch: Vec<Op>) -> Result<(), StorageError>;
    /// Recorre una columna en orden de clave; `f` devuelve `false` para cortar.
    fn for_each(
        &self,
        col: Column,
        f: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StorageError>;
}

type MemMap = BTreeMap<(Column, Vec<u8>), Vec<u8>>;

/// Almacén en memoria (pruebas y regtest efímero).
#[derive(Default)]
pub struct MemoryStore {
    inner: RwLock<MemMap>,
}

impl KvStore for MemoryStore {
    fn get(&self, col: Column, key: &[u8]) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self.inner.read().get(&(col, key.to_vec())).cloned())
    }
    fn write(&self, batch: Vec<Op>) -> Result<(), StorageError> {
        let mut m = self.inner.write();
        for op in batch {
            match op {
                Op::Put(c, k, v) => {
                    m.insert((c, k), v);
                }
                Op::Delete(c, k) => {
                    m.remove(&(c, k));
                }
            }
        }
        Ok(())
    }
    fn for_each(
        &self,
        col: Column,
        f: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StorageError> {
        let m = self.inner.read();
        for ((_, k), v) in m
            .range((col, Vec::new())..)
            .take_while(|((c, _), _)| *c == col)
        {
            if !f(k, v) {
                break;
            }
        }
        Ok(())
    }
}
