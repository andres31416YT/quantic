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
    /// txid → bloque, altura y posición (`txindex`, opcional).
    TxIndex,
    /// compromiso ‖ altura ‖ posición ‖ … → salidas y gastos (`addrindex`, opcional).
    AddrIndex,
    /// Cartera vigilada del nodo (solo compromisos y etiquetas, nunca llaves): direcciones y
    /// sus salidas y gastos, con deshacer en reorganizaciones.
    Wallet,
}

impl Column {
    /// Todas las columnas.
    pub const ALL: [Column; 11] = [
        Column::Headers,
        Column::Blocks,
        Column::Undo,
        Column::Utxo,
        Column::Commits,
        Column::Checkpoints,
        Column::Meta,
        Column::AuxPow,
        Column::TxIndex,
        Column::AddrIndex,
        Column::Wallet,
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
            Column::TxIndex => "txindex",
            Column::AddrIndex => "addrindex",
            Column::Wallet => "wallet",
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
    /// Recorre una columna en orden de clave desde la primera clave ≥ `start`; `f` devuelve
    /// `false` para cortar (para leer un prefijo sin recorrer la columna entera).
    fn for_each_from(
        &self,
        col: Column,
        start: &[u8],
        f: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StorageError>;
    /// Cuánta memoria usa el motor, si lo sabe (RocksDB sí; el almacén en memoria, no).
    fn memoria(&self) -> Option<Memoria> {
        None
    }
}

/// Memoria del motor de almacenamiento, en bytes (propiedades de RocksDB).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Memoria {
    /// Memtables activas y sin volcar de todas las familias (`cur-size-all-mem-tables`).
    pub memtables: u64,
    /// Memtables inmutables que esperan su volcado (`num-immutable-mem-table`).
    pub inmutables: u64,
    /// Caché de bloques (`block-cache-usage`; compartida, se cuenta una vez).
    pub cache_bloques: u64,
    /// Índices y filtros de las tablas abiertas (`estimate-table-readers-mem`).
    pub lectores: u64,
    /// Tablas SST en disco (`total-sst-files-size`).
    pub sst: u64,
    /// La familia con más memtable y cuánto tiene.
    pub mayor: (&'static str, u64),
}

/// Recorre las claves de `col` que empiezan con `prefix`.
pub fn for_each_prefix(
    store: &dyn KvStore,
    col: Column,
    prefix: &[u8],
    f: &mut dyn FnMut(&[u8], &[u8]) -> bool,
) -> Result<(), StorageError> {
    store.for_each_from(col, prefix, &mut |k, v| k.starts_with(prefix) && f(k, v))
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
        self.for_each_from(col, &[], f)
    }
    fn for_each_from(
        &self,
        col: Column,
        start: &[u8],
        f: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StorageError> {
        let m = self.inner.read();
        for ((_, k), v) in m
            .range((col, start.to_vec())..)
            .take_while(|((c, _), _)| *c == col)
        {
            if !f(k, v) {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;

    fn all(s: &dyn KvStore, col: Column) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut v = Vec::new();
        s.for_each(col, &mut |k, val| {
            v.push((k.to_vec(), val.to_vec()));
            true
        })
        .unwrap();
        v
    }

    /// Lo que cualquier [`KvStore`] tiene que cumplir. La corren `MemoryStore` y `RocksStore`.
    pub(crate) fn conformance(s: &dyn KvStore) {
        // Vacío.
        assert_eq!(s.get(Column::Utxo, b"a").unwrap(), None);
        assert!(all(s, Column::Utxo).is_empty());
        // Las columnas no se mezclan.
        s.write(vec![
            Op::Put(Column::Utxo, b"k".to_vec(), b"utxo".to_vec()),
            Op::Put(Column::Meta, b"k".to_vec(), b"meta".to_vec()),
        ])
        .unwrap();
        assert_eq!(s.get(Column::Utxo, b"k").unwrap().unwrap(), b"utxo");
        assert_eq!(s.get(Column::Meta, b"k").unwrap().unwrap(), b"meta");
        assert_eq!(s.get(Column::Blocks, b"k").unwrap(), None);
        // Dentro de un lote cuenta el orden: lo último gana.
        s.write(vec![
            Op::Put(Column::Utxo, b"x".to_vec(), b"1".to_vec()),
            Op::Delete(Column::Utxo, b"x".to_vec()),
            Op::Delete(Column::Utxo, b"y".to_vec()),
            Op::Put(Column::Utxo, b"y".to_vec(), b"2".to_vec()),
            Op::Put(Column::Utxo, b"k".to_vec(), b"nuevo".to_vec()),
        ])
        .unwrap();
        assert_eq!(s.get(Column::Utxo, b"x").unwrap(), None);
        assert_eq!(s.get(Column::Utxo, b"y").unwrap().unwrap(), b"2");
        assert_eq!(s.get(Column::Utxo, b"k").unwrap().unwrap(), b"nuevo");
        // Borrar lo que no existe no es error.
        s.write(vec![Op::Delete(Column::Undo, b"nada".to_vec())])
            .unwrap();
        // Recorrido en orden de clave (bytes), solo de esa columna, y se puede cortar.
        s.write(vec![
            Op::Put(Column::Headers, vec![0x02], vec![2]),
            Op::Put(Column::Headers, vec![0x01, 0xff], vec![1]),
            Op::Put(Column::Headers, vec![0x10], vec![3]),
            Op::Put(Column::Headers, vec![], vec![0]),
        ])
        .unwrap();
        let keys: Vec<Vec<u8>> = all(s, Column::Headers)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert_eq!(keys, vec![vec![], vec![0x01, 0xff], vec![0x02], vec![0x10]]);
        let mut n = 0;
        s.for_each(Column::Headers, &mut |_, _| {
            n += 1;
            n < 2
        })
        .unwrap();
        assert_eq!(n, 2, "se corta cuando f devuelve false");
        // Desde una clave: la primera ≥ `start`, aunque `start` no exista; y por prefijo.
        let mut desde = Vec::new();
        s.for_each_from(Column::Headers, &[0x01, 0x00], &mut |k, _| {
            desde.push(k.to_vec());
            true
        })
        .unwrap();
        assert_eq!(desde, vec![vec![0x01, 0xff], vec![0x02], vec![0x10]]);
        let mut pre = Vec::new();
        for_each_prefix(s, Column::Headers, &[0x01], &mut |k, _| {
            pre.push(k.to_vec());
            true
        })
        .unwrap();
        assert_eq!(pre, vec![vec![0x01, 0xff]]);
        let mut nada = 0;
        s.for_each_from(Column::Headers, &[0x11], &mut |_, _| {
            nada += 1;
            true
        })
        .unwrap();
        assert_eq!(nada, 0, "no pasa a la columna siguiente");
        // Valores grandes (un bloque de 8 MB).
        let big = vec![0xab; 8_000_000];
        s.write(vec![Op::Put(Column::Blocks, b"b".to_vec(), big.clone())])
            .unwrap();
        assert_eq!(s.get(Column::Blocks, b"b").unwrap().unwrap(), big);
        // Lote vacío.
        s.write(Vec::new()).unwrap();
    }

    #[test]
    fn memoria_cumple_el_contrato() {
        conformance(&MemoryStore::default());
    }

    #[test]
    fn nombres_de_columna_unicos() {
        let mut names: Vec<&str> = Column::ALL.iter().map(|c| c.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Column::ALL.len());
    }
}
