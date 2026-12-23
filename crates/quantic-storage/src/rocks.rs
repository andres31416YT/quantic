//! Backend RocksDB: una familia de columnas por [`Column`], compresión zstd en bloques,
//! LZ4 en UTXO (lecturas calientes), WAL sincronizado al confirmar cada bloque.
use std::path::Path;

use rocksdb::{
    ColumnFamilyDescriptor, DB, DBCompressionType, Direction, IteratorMode, Options, WriteBatch,
    WriteOptions,
};

use crate::{Column, KvStore, Memoria, Op, StorageError};

/// Almacén RocksDB.
pub struct RocksStore {
    db: DB,
}

/// Tope de memoria de las memtables de **todas** las familias juntas. Al pasarlo, RocksDB vuelca
/// la más grande a disco. Sin él, cada una de las 11 familias guarda hasta dos búferes de 64 MiB
/// (unos 1,4 GiB) antes de volcar, y las que reciben poco no se vuelcan nunca: la memoria del
/// nodo sigue a lo escrito. No cambia el WAL (se sigue sincronizando en cada escritura) ni el
/// formato en disco. Ver `medicion/memoria_nodo.py`.
pub const TOPE_MEMTABLES: usize = 64 << 20;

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
        opts.set_db_write_buffer_size(TOPE_MEMTABLES);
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
    fn memoria(&self) -> Option<Memoria> {
        let mut m = Memoria::default();
        for c in Column::ALL {
            let cf = self.db.cf_handle(c.name())?;
            let p = |n: &str| {
                self.db
                    .property_int_value_cf(&cf, n)
                    .ok()
                    .flatten()
                    .unwrap_or(0)
            };
            let mt = p("rocksdb.cur-size-all-mem-tables");
            m.memtables += mt;
            m.inmutables += p("rocksdb.num-immutable-mem-table");
            m.lectores += p("rocksdb.estimate-table-readers-mem");
            m.sst += p("rocksdb.total-sst-files-size");
            m.cache_bloques = m.cache_bloques.max(p("rocksdb.block-cache-usage"));
            if mt > m.mayor.1 {
                m.mayor = (c.name(), mt);
            }
        }
        Some(m)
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

    #[test]
    fn la_memoria_de_rocksdb_se_puede_leer() {
        let p = tmp("memoria");
        let s = RocksStore::open(&p).unwrap();
        s.write(vec![Op::Put(
            Column::Blocks,
            b"b".to_vec(),
            vec![7; 1 << 20],
        )])
        .unwrap();
        let m = s.memoria().unwrap();
        assert!(m.memtables >= 1 << 20, "{m:?}");
        assert_eq!(m.mayor.0, Column::Blocks.name());
        drop(s);
        let _ = std::fs::remove_dir_all(&p);
    }

    /// Valor de la escritura `i` de la prueba de SIGKILL: 64 KiB que dependen de `i`.
    fn valor(i: u64) -> Vec<u8> {
        let mut v = vec![(i % 251) as u8; 64 << 10];
        v[..8].copy_from_slice(&i.to_be_bytes());
        v
    }

    const HIJO: &str = "QUANTIC_ROCKS_SIGKILL_HIJO";

    /// Un SIGKILL no pierde nada de lo que `write` ya confirmó, también con volcados de memtables
    /// en marcha (el tope de [`TOPE_MEMTABLES`] los provoca: cada ronda escribe más que eso).
    /// El hijo es esta misma prueba con [`HIJO`]: escribe bloques, cada uno en su lote
    /// sincronizado, y anuncia cada uno tras confirmarse. El padre lo mata a media escritura,
    /// reabre la base y exige todos los anunciados.
    #[cfg(unix)]
    #[test]
    fn un_sigkill_no_pierde_ninguna_escritura_confirmada() {
        use std::io::{BufRead, BufReader, Write};
        if let Ok(ruta) = std::env::var(HIJO) {
            let (ruta, desde) = ruta.split_once('|').unwrap();
            let desde: u64 = desde.parse().unwrap();
            let s = RocksStore::open(Path::new(ruta)).unwrap();
            let mut out = std::io::stdout().lock();
            for i in desde.. {
                s.write(vec![
                    Op::Put(Column::Blocks, i.to_be_bytes().to_vec(), valor(i)),
                    Op::Put(Column::Meta, b"punta".to_vec(), i.to_be_bytes().to_vec()),
                ])
                .unwrap();
                writeln!(out, "confirmado {i}").unwrap();
                out.flush().unwrap();
            }
            return;
        }
        let p = tmp("sigkill");
        let mut desde = 0u64;
        // Tres rondas, cortadas en puntos distintos: tras ~1,5, ~2 y ~2,5 veces el tope.
        for (ronda, corte) in [1500u64, 2000, 2500].into_iter().enumerate() {
            let mut hijo = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "rocks::tests::un_sigkill_no_pierde_ninguna_escritura_confirmada",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(HIJO, format!("{}|{desde}", p.display()))
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let mut ultimo = None;
            let lector = BufReader::new(hijo.stdout.take().unwrap());
            for l in lector.lines() {
                let l = l.unwrap();
                if let Some(n) = l.strip_prefix("confirmado ") {
                    let n: u64 = n.parse().unwrap();
                    ultimo = Some(n);
                    if n >= desde + corte {
                        hijo.kill().unwrap(); // SIGKILL
                        break;
                    }
                }
            }
            hijo.wait().unwrap();
            let ultimo = ultimo.expect("el hijo no escribió nada");
            assert!(
                ultimo >= desde + corte,
                "ronda {ronda}: el hijo terminó antes"
            );
            let s = RocksStore::open(&p).unwrap();
            for i in 0..=ultimo {
                assert_eq!(
                    s.get(Column::Blocks, &i.to_be_bytes()).unwrap().as_deref(),
                    Some(valor(i).as_slice()),
                    "ronda {ronda}: falta la escritura {i} (la última confirmada fue {ultimo})"
                );
            }
            let punta = s.get(Column::Meta, b"punta").unwrap().unwrap();
            let punta = u64::from_be_bytes(punta.as_slice().try_into().unwrap());
            assert!(punta >= ultimo, "ronda {ronda}: punta {punta} < {ultimo}");
            // Lo que se escribió tras el último anuncio puede estar o no, pero entero.
            if punta > ultimo {
                assert_eq!(
                    s.get(Column::Blocks, &punta.to_be_bytes())
                        .unwrap()
                        .as_deref(),
                    Some(valor(punta).as_slice())
                );
            }
            desde = punta + 1;
            // Hubo volcados a SST durante las escrituras: la prueba ejerce el tope.
            assert!(s.memoria().unwrap().sst > 0, "ronda {ronda}: sin volcados");
        }
        let _ = std::fs::remove_dir_all(&p);
    }
}
