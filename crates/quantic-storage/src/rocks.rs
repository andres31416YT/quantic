//! Backend RocksDB: una familia de columnas por [`Column`], compresión zstd en bloques,
//! LZ4 en UTXO (lecturas calientes), WAL sincronizado al confirmar cada bloque.
use std::path::Path;

use rocksdb::{
    ColumnFamilyDescriptor, DB, DBCompressionType, Direction, IteratorMode, Options, WriteBatch,
    WriteOptions,
};

use crate::{Column, KvStore, Op, StorageError};

/// Almacén RocksDB.
pub struct RocksStore {
    db: DB,
}

fn err(e: rocksdb::Error) -> StorageError {
    StorageError::Backend(e.to_string())
}

impl RocksStore {
    /// Abre o crea la base en `path`.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        let mut opts = Options::default();
        opts.create_if_missing(true);
        opts.create_missing_column_families(true);
        opts.set_max_open_files(1024);
        let cfs = Column::ALL.iter().map(|c| {
            let mut o = Options::default();
            o.set_compression_type(match c {
                Column::Blocks | Column::Undo => DBCompressionType::Zstd,
                _ => DBCompressionType::Lz4,
            });
            ColumnFamilyDescriptor::new(c.name(), o)
        });
        let db = DB::open_cf_descriptors(&opts, path, cfs).map_err(err)?;
        Ok(Self { db })
    }
}

impl KvStore for RocksStore {
    fn for_each(
        &self,
        col: Column,
        f: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StorageError> {
        let cf = self
            .db
            .cf_handle(col.name())
            .ok_or_else(|| StorageError::Backend("cf".into()))?;
        for item in self.db.iterator_cf(&cf, IteratorMode::Start) {
            let (k, v) = item.map_err(err)?;
            if !f(&k, &v) {
                break;
            }
        }
        Ok(())
    }
    fn for_each_from(
        &self,
        col: Column,
        start: &[u8],
        f: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), StorageError> {
        let cf = self
            .db
            .cf_handle(col.name())
            .ok_or_else(|| StorageError::Backend("cf".into()))?;
        let mode = IteratorMode::From(start, Direction::Forward);
        for item in self.db.iterator_cf(&cf, mode) {
            let (k, v) = item.map_err(err)?;
            if !f(&k, &v) {
                break;
            }
        }
        Ok(())
    }
    fn get(&self, col: Column, key: &[u8]) -> Result<Option<Vec<u8>>, StorageError> {
        let cf = self
            .db
            .cf_handle(col.name())
            .ok_or_else(|| StorageError::Backend("cf".into()))?;
        self.db.get_cf(&cf, key).map_err(err)
    }
    fn write(&self, batch: Vec<Op>) -> Result<(), StorageError> {
        let mut wb = WriteBatch::default();
        for op in batch {
            match op {
                Op::Put(c, k, v) => {
                    let cf = self
                        .db
                        .cf_handle(c.name())
                        .ok_or_else(|| StorageError::Backend("cf".into()))?;
                    wb.put_cf(&cf, k, v);
                }
                Op::Delete(c, k) => {
                    let cf = self
                        .db
                        .cf_handle(c.name())
                        .ok_or_else(|| StorageError::Backend("cf".into()))?;
                    wb.delete_cf(&cf, k);
                }
            }
        }
        let mut wo = WriteOptions::default();
        wo.set_sync(true);
        self.db.write_opt(wb, &wo).map_err(err)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("quantic-rocks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn rocksdb_cumple_el_contrato() {
        let p = tmp("contrato");
        crate::tests::conformance(&RocksStore::open(&p).unwrap());
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn rocksdb_persiste_al_reabrir() {
        let p = tmp("reabrir");
        {
            let s = RocksStore::open(&p).unwrap();
            s.write(vec![
                Op::Put(Column::Meta, b"tip".to_vec(), b"abc".to_vec()),
                Op::Put(Column::Utxo, b"o".to_vec(), b"c".to_vec()),
            ])
            .unwrap();
        }
        let s = RocksStore::open(&p).unwrap();
        assert_eq!(s.get(Column::Meta, b"tip").unwrap().unwrap(), b"abc");
        assert_eq!(s.get(Column::Utxo, b"o").unwrap().unwrap(), b"c");
        drop(s);
        let _ = std::fs::remove_dir_all(&p);
    }
}
