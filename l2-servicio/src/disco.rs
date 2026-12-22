//! Estado del servicio en disco.
//!
//! - `lotes/00000000.bin`, `00000001.bin`…: cada publicación (lote, barridos y transacción de la
//!   cadena base), **escrita antes de mandar la transacción al nodo**. Así, un corte entre las dos
//!   cosas no pierde nada: al arrancar se vuelve a mandar.
//! - `pendientes.bin`: transacciones aceptadas que todavía no entraron en un lote.
//! - `depositos.bin`: depósitos registrados que todavía no se barrieron.
//!
//! Cada archivo se escribe entero en uno temporal, se sincroniza y se renombra: después de un
//! corte queda la versión vieja o la nueva, nunca una a medias. El estado de la L2 no se guarda:
//! se reconstruye aplicando los lotes en orden.

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail, ensure};
use quantic_l2_federada::{
    codigo::{self, MalFormado},
    puente::{Deposito, Publicacion},
    tx::Firmada,
};
use quantic_primitives::{Hash48, OutPoint};

/// Tope de un archivo que se lee: nada de lo que guarda el servicio se acerca a esto.
const MAX_ARCHIVO: u64 = 64 * 1024 * 1024;

/// La carpeta de datos del servicio.
pub struct Disco {
    dir: PathBuf,
}

/// Escribe `bytes` en `ruta` de forma atómica.
fn escribir(ruta: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = ruta.with_extension("tmp");
    {
        let mut f = File::create(&tmp).with_context(|| format!("{}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, ruta)?;
    // El renombre queda en disco al sincronizar la carpeta. En Windows una carpeta no se puede
    // abrir como archivo (da «acceso denegado»); ahí basta el renombre, como en `mempool_file`
    // del nodo. En Unix, a diferencia del nodo, un fallo al sincronizar es un error.
    #[cfg(unix)]
    if let Some(dir) = ruta.parent() {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

fn leer(ruta: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    match fs::metadata(ruta) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
        Ok(m) => ensure!(
            m.len() <= MAX_ARCHIVO,
            "{} es demasiado grande",
            ruta.display()
        ),
    }
    Ok(Some(fs::read(ruta)?))
}

/// Lista de elementos de largo variable: u32 de largo y los bytes de cada uno.
fn lista(partes: impl Iterator<Item = Vec<u8>>) -> Vec<u8> {
    let mut b = Vec::new();
    for p in partes {
        b.extend_from_slice(&u32::try_from(p.len()).unwrap_or(u32::MAX).to_le_bytes());
        b.extend_from_slice(&p);
    }
    b
}

fn partes(mut b: &[u8]) -> Result<Vec<&[u8]>, MalFormado> {
    let mut v = Vec::new();
    while !b.is_empty() {
        if b.len() < 4 {
            return Err(MalFormado);
        }
        let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
        b = &b[4..];
        if b.len() < n {
            return Err(MalFormado);
        }
        v.push(&b[..n]);
        b = &b[n..];
    }
    Ok(v)
}

fn deposito_a_bytes(d: &Deposito) -> Vec<u8> {
    [
        &d.origen.txid.0[..],
        &d.origen.vout.to_le_bytes(),
        &d.valor.to_le_bytes(),
        &d.cuenta.0,
    ]
    .concat()
}

fn deposito_de_bytes(b: &[u8]) -> Result<Deposito, MalFormado> {
    if b.len() != 48 + 4 + 8 + 48 {
        return Err(MalFormado);
    }
    let txid = Hash48::from_slice(&b[..48]).ok_or(MalFormado)?;
    let vout = u32::from_le_bytes([b[48], b[49], b[50], b[51]]);
    let mut v = [0u8; 8];
    v.copy_from_slice(&b[52..60]);
    let cuenta = Hash48::from_slice(&b[60..]).ok_or(MalFormado)?;
    Ok(Deposito {
        origen: OutPoint { txid, vout },
        valor: u64::from_le_bytes(v),
        cuenta,
    })
}

impl Disco {
    /// Abre (o crea, solo para el usuario) la carpeta `dir`.
    pub fn abrir(dir: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(dir.join("lotes"))
            .with_context(|| format!("no se pudo crear {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    fn ruta_lote(&self, n: u64) -> PathBuf {
        self.dir.join("lotes").join(format!("{n:08}.bin"))
    }

    /// El lote `n`, si está.
    pub fn lote(&self, n: u64) -> anyhow::Result<Option<Vec<u8>>> {
        leer(&self.ruta_lote(n))
    }

    /// Todos los lotes, en orden. Falla si falta uno en el medio o alguno está mal formado.
    pub fn lotes(&self) -> anyhow::Result<Vec<Publicacion>> {
        let mut v = Vec::new();
        while let Some(b) = self.lote(v.len() as u64)? {
            let p = codigo::publicacion_de_bytes(&b)
                .with_context(|| format!("lote {} mal formado", v.len()))?;
            v.push(p);
        }
        let hay = fs::read_dir(self.dir.join("lotes"))?
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
            .count();
        if hay != v.len() {
            bail!(
                "faltan lotes en {}: hay {hay} archivos y {} seguidos desde el 0",
                self.dir.display(),
                v.len()
            );
        }
        Ok(v)
    }

    /// Guarda el lote `n`. Si ya hay uno con ese número, tiene que ser idéntico.
    pub fn guardar_lote(&self, n: u64, p: &Publicacion) -> anyhow::Result<()> {
        let b = codigo::publicacion_a_bytes(p);
        let ruta = self.ruta_lote(n);
        if let Some(viejo) = leer(&ruta)? {
            ensure!(viejo == b, "ya hay otro lote {n} en {}", ruta.display());
            return Ok(());
        }
        escribir(&ruta, &b)
    }

    /// Transacciones pendientes guardadas.
    pub fn pendientes(&self) -> anyhow::Result<Vec<Firmada>> {
        let Some(b) = leer(&self.dir.join("pendientes.bin"))? else {
            return Ok(Vec::new());
        };
        partes(&b)
            .and_then(|v| v.into_iter().map(codigo::firmada_de_bytes).collect())
            .context("pendientes.bin mal formado")
    }

    /// Guarda las transacciones pendientes.
    pub fn guardar_pendientes(&self, v: &[Firmada]) -> anyhow::Result<()> {
        escribir(
            &self.dir.join("pendientes.bin"),
            &lista(v.iter().map(codigo::firmada_a_bytes)),
        )
    }

    /// Depósitos registrados sin barrer.
    pub fn depositos(&self) -> anyhow::Result<Vec<Deposito>> {
        let Some(b) = leer(&self.dir.join("depositos.bin"))? else {
            return Ok(Vec::new());
        };
        partes(&b)
            .and_then(|v| v.into_iter().map(deposito_de_bytes).collect())
            .context("depositos.bin mal formado")
    }

    /// Guarda los depósitos registrados.
    pub fn guardar_depositos(&self, v: &[Deposito]) -> anyhow::Result<()> {
        escribir(
            &self.dir.join("depositos.bin"),
            &lista(v.iter().map(deposito_a_bytes)),
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(n: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("l2-disco-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        Tmp(d)
    }

    #[test]
    fn depositos_ida_y_vuelta_y_vacio() {
        let t = tmp("dep");
        let d = Disco::abrir(&t.0).unwrap();
        assert!(d.depositos().unwrap().is_empty());
        assert!(d.pendientes().unwrap().is_empty());
        assert!(d.lotes().unwrap().is_empty());
        let x = Deposito {
            origen: OutPoint {
                txid: Hash48([1; 48]),
                vout: 7,
            },
            valor: 5,
            cuenta: Hash48([2; 48]),
        };
        d.guardar_depositos(&[x, x]).unwrap();
        assert_eq!(d.depositos().unwrap(), vec![x, x]);
        // Sin restos del temporal.
        assert!(!t.0.join("depositos.tmp").exists());
    }

    #[test]
    fn mal_formados_y_huecos() {
        let t = tmp("mal");
        let d = Disco::abrir(&t.0).unwrap();
        fs::write(t.0.join("depositos.bin"), [1, 0, 0, 0, 9]).unwrap();
        assert!(d.depositos().is_err());
        fs::write(t.0.join("pendientes.bin"), [200, 0, 0]).unwrap();
        assert!(d.pendientes().is_err());
        // Un lote 1 sin el 0.
        fs::write(t.0.join("lotes").join("00000001.bin"), [0]).unwrap();
        assert!(d.lotes().is_err());
        fs::write(t.0.join("lotes").join("00000000.bin"), [0]).unwrap();
        assert!(d.lotes().is_err(), "lote mal formado");
    }
}
