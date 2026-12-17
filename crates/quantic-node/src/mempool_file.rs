//! `mempool.dat` en la carpeta de la red: se guarda al apagar y se recarga al arrancar
//! (`persistmempool = true`, el predeterminado).
//!
//! * **Guardar:** archivo temporal en la misma carpeta, `fsync`, y `rename` encima del anterior
//!   (atómico: un corte a la mitad deja el archivo viejo o el nuevo, nunca uno a medias). En
//!   Unix, solo lo puede leer su usuario (0600).
//! * **Recargar:** el archivo no es de confianza. Se lee con tope de tamaño, se exige formato
//!   estricto (versión, red y SHA3-384: ver [`quantic_mempool::persist`]) y cada tx vuelve a
//!   pasar por la validación completa contra el UTXO actual ([`crate::pool::reaccept`]). Un
//!   archivo dañado se descarta entero y el nodo arranca con la mempool vacía.
//! * **Caducidad:** un archivo guardado hace más de [`MAX_FILE_AGE_SECS`] (o con hora futura) se
//!   descarta entero; una tx que entró hace más de [`EXPIRY_BLOCKS`] bloques, también.
use std::{
    io::Write,
    path::{Path, PathBuf},
};

use quantic_chainstate::Chain;
use quantic_mempool::{Mempool, persist};

/// Nombre del archivo.
pub const FILE_NAME: &str = "mempool.dat";
/// Edad máxima del archivo: 14 días.
pub const MAX_FILE_AGE_SECS: u64 = 14 * 86_400;
/// Tolerancia a un reloj que atrasa respecto de la hora de guardado.
pub const MAX_FUTURE_SECS: u64 = 2 * 3_600;
/// Una tx que entró hace más de 10 080 bloques (14 días de bloques de 120 s) no se recarga.
pub const EXPIRY_BLOCKS: u64 = 10_080;
/// Bytes que el archivo puede ocupar por encima del tope de la mempool (encabezados).
const FILE_SLACK: u64 = 16 * 1024 * 1024;

/// Ruta del archivo en la carpeta de la red.
pub fn path(network_datadir: &Path) -> PathBuf {
    network_datadir.join(FILE_NAME)
}

/// Resultado de la recarga.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LoadStats {
    /// Transacciones en el archivo.
    pub read: usize,
    /// Aceptadas después de revalidarlas.
    pub accepted: usize,
    /// Descartadas por caducas.
    pub expired: usize,
}

/// Error al recargar: el archivo se ignora entero.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// No se pudo leer.
    #[error("no se pudo leer {0}: {1}")]
    Io(PathBuf, std::io::Error),
    /// Más grande de lo que puede ocupar una mempool de este tope.
    #[error("{0} mide {1} bytes, más que el tope de {2}")]
    TooBig(PathBuf, u64, u64),
    /// Formato.
    #[error(transparent)]
    Format(#[from] persist::DecodeError),
    /// Guardado hace demasiado (o en el futuro).
    #[error("mempool.dat caducado (guardado en {saved_at}, ahora {now})")]
    Stale {
        /// Hora de guardado.
        saved_at: u64,
        /// Hora actual.
        now: u64,
    },
}

/// Guarda la mempool de forma atómica.
pub fn save(path: &Path, mp: &Mempool, network: [u8; 4], now: u64) -> std::io::Result<()> {
    let bytes = persist::encode(network, now, &mp.snapshot());
    write_atomic(path, &bytes)
}

/// Escribe `bytes` en `path` de forma atómica: temporal + `fsync` + `rename` (+ `fsync` de la
/// carpeta en Unix). El temporal se crea nuevo y, en Unix, con permisos 0600.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("dat.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let res = (|| {
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res?;
    #[cfg(unix)]
    if let Some(dir) = path.parent()
        && let Ok(d) = std::fs::File::open(dir)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Separa las tx que entraron hace más de [`EXPIRY_BLOCKS`] bloques. Devuelve las que quedan
/// (en el mismo orden) y cuántas caducaron.
pub fn drop_expired(
    txs: Vec<(quantic_primitives::Transaction, u64)>,
    tip_height: u64,
) -> (Vec<(quantic_primitives::Transaction, u64)>, usize) {
    let n = txs.len();
    let kept: Vec<_> = txs
        .into_iter()
        .filter(|(_, h)| h.saturating_add(EXPIRY_BLOCKS) >= tip_height)
        .collect();
    let expired = n - kept.len();
    (kept, expired)
}

/// Recarga `mempool.dat` en `mp`, revalidando cada tx contra `chain`. `Ok(None)` si no hay
/// archivo. `max_mempool_bytes`: el tope configurado de la mempool (el archivo no puede ser
/// mucho más grande). Ver el módulo.
pub fn load(
    path: &Path,
    chain: &Chain,
    mp: &mut Mempool,
    now: u64,
    max_mempool_bytes: u64,
) -> Result<Option<LoadStats>, LoadError> {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(LoadError::Io(path.into(), e)),
    };
    let cap = max_mempool_bytes.saturating_add(FILE_SLACK);
    if len > cap {
        return Err(LoadError::TooBig(path.into(), len, cap));
    }
    let bytes = std::fs::read(path).map_err(|e| LoadError::Io(path.into(), e))?;
    let saved = persist::decode(&bytes, chain.params().magic)?;
    if saved.saved_at.saturating_add(MAX_FILE_AGE_SECS) < now
        || saved.saved_at > now.saturating_add(MAX_FUTURE_SECS)
    {
        return Err(LoadError::Stale {
            saved_at: saved.saved_at,
            now,
        });
    }
    let tip_height = chain.tip().map_or(0, |t| t.height);
    let mut stats = LoadStats {
        read: saved.txs.len(),
        ..LoadStats::default()
    };
    let (fresh, expired) = drop_expired(saved.txs, tip_height);
    stats.expired = expired;
    let heights: std::collections::HashMap<_, _> = fresh
        .iter()
        .map(|(tx, h)| (quantic_crypto::ids::txid(tx), *h))
        .collect();
    let fresh = fresh.into_iter().map(|(tx, _)| tx);
    let ok = crate::pool::reaccept(chain, mp, fresh);
    for id in &ok {
        if let Some(h) = heights.get(id) {
            mp.restore_entry_height(id, *h);
        }
    }
    stats.accepted = ok.len();
    Ok(Some(stats))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use quantic_primitives::Transaction;

    fn tx(n: u32) -> Transaction {
        Transaction {
            version: 1,
            inputs: Vec::new(),
            outputs: Vec::new(),
            lock_time: n,
            extensions: Vec::new(),
        }
    }

    #[test]
    fn caducan_las_de_mas_de_10080_bloques() {
        let txs = vec![(tx(1), 0), (tx(2), 10), (tx(3), 20_000), (tx(4), 9)];
        let (kept, expired) = drop_expired(txs, 10_090);
        assert_eq!(expired, 2);
        assert_eq!(kept, vec![(tx(2), 10), (tx(3), 20_000)]);
        let (kept, expired) = drop_expired(vec![(tx(1), 0)], EXPIRY_BLOCKS);
        assert_eq!((kept.len(), expired), (1, 0));
    }

    /// Escritura atómica: reemplaza el archivo, no deja el temporal y en Unix queda 0600.
    #[test]
    fn escritura_atomica() {
        let dir = std::env::temp_dir().join(format!("qmpl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = path(&dir);
        write_atomic(&p, b"uno").unwrap();
        // Un temporal viejo (de un corte anterior) no estorba.
        std::fs::write(p.with_extension("dat.tmp"), b"basura").unwrap();
        write_atomic(&p, b"dos").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"dos");
        assert!(!p.with_extension("dat.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(m & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
