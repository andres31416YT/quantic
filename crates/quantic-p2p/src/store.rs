//! Archivos propios del nodo P2P (`banlist.dat`, y luego `peers.dat` y `anchors.dat`).
//!
//! Formato: `magic (4 B) ‖ versión (1 B) ‖ carga ‖ suma (4 B)`, donde la suma son los primeros
//! 4 bytes de SHA3-384 de todo lo anterior. Se escribe en un archivo temporal y se renombra, así
//! un corte de luz deja el archivo viejo o el nuevo, nunca uno a medias. Un archivo que no pasa
//! la verificación se ignora: el nodo arranca con la lista vacía, sin pánico.
use std::{
    io::Write,
    path::{Path, PathBuf},
};

use quantic_crypto::hash::sha3_384;

/// Tamaño máximo que se acepta leer (los archivos legítimos son mucho menores).
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

fn checksum(b: &[u8]) -> [u8; 4] {
    let h = sha3_384(b);
    [h.0[0], h.0[1], h.0[2], h.0[3]]
}

/// Arma el contenido completo de un archivo.
pub fn seal(magic: [u8; 4], version: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 9);
    v.extend_from_slice(&magic);
    v.push(version);
    v.extend_from_slice(payload);
    let c = checksum(&v);
    v.extend_from_slice(&c);
    v
}

/// Verifica magic, versión y suma; devuelve la carga.
pub fn open(magic: [u8; 4], version: u8, b: &[u8]) -> Option<&[u8]> {
    if b.len() < 9 {
        return None;
    }
    let (body, sum) = b.split_at(b.len() - 4);
    if checksum(body) != sum || body.get(..4)? != magic || *body.get(4)? != version {
        return None;
    }
    body.get(5..)
}

/// Escribe de forma atómica (temporal + renombrar). En Unix, solo legible por el usuario.
pub fn write_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = PathBuf::from(path);
    tmp.as_mut_os_string().push(".tmp");
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Lee un archivo con tope de tamaño. `None` si no existe, es enorme o no se puede leer.
pub fn read_limited(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sellar_y_abrir() {
        let s = seal(*b"TEST", 1, b"hola");
        assert_eq!(open(*b"TEST", 1, &s), Some(&b"hola"[..]));
        assert_eq!(open(*b"TEST", 2, &s), None);
        assert_eq!(open(*b"XXXX", 1, &s), None);
        for i in 0..s.len() {
            let mut c = s.clone();
            if let Some(b) = c.get_mut(i) {
                *b ^= 1;
            }
            assert_eq!(open(*b"TEST", 1, &c), None, "byte {i}");
        }
        assert_eq!(open(*b"TEST", 1, &s[..5]), None);
    }
}
