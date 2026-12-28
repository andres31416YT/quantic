//! Estado del servicio en disco.
//!
//! - `lotes/00000000.bin`, `00000001.bin`…: cada publicación (lote, barridos y transacción de la
//!   cadena base), **escrita antes de mandar la transacción al nodo**. Así, un corte entre las dos
//!   cosas no pierde nada: al arrancar se vuelve a mandar.
//! - `pendientes.reg`: registro de las transacciones aceptadas que todavía no entraron en un
//!   lote. Cada una se **añade al final** y se sincroniza antes de responder «aceptada»; el
//!   registro se reescribe entero solo al armar un lote y al arrancar. Reemplaza a
//!   `pendientes.bin` (el archivo entero en cada petición), que se lee una vez si está.
//! - `depositos.bin`: depósitos registrados que todavía no se barrieron.
//!
//! Lo que se reescribe entero va primero a un temporal, se sincroniza y se renombra: después de
//! un corte queda la versión vieja o la nueva, nunca una a medias. En el registro, cada entrada
//! lleva una marca, su largo y una suma de comprobación. Si el final no forma una entrada sana,
//! se copia a `pendientes.reg.descartado-<segundos>-<n>` (sincronizada, sin pisar copias
//! anteriores; si no se puede, el servicio no arranca) y se descarta. Si viene de un corte a
//! mitad de escritura, todavía no se había respondido «aceptada»; si la última entrada se dañó
//! después de escribirla, puede ser una transacción ya aceptada, y la copia permite revisarla.
//! Si hay daño antes del final, el servicio no arranca y lo dice. El estado de la L2 no se guarda: se reconstruye aplicando los lotes en
//! orden.

use std::{
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::{Context, bail, ensure};
use quantic_crypto::hash::tagged;
use quantic_l2_federada::{
    codigo::{self, MalFormado},
    puente::{Deposito, Publicacion},
    tx::Firmada,
};
use quantic_primitives::{Hash48, OutPoint};

/// Tope de un archivo que se lee: nada de lo que guarda el servicio se acerca a esto.
const MAX_ARCHIVO: u64 = 64 * 1024 * 1024;
/// Propuesta de lote que espera firmas (con miembros separados).
const PROPUESTA: &str = "propuesta.json";
/// Versiones del último lote reemplazado por tarifa (`docs/l2/federada.md` § 11, salida D).
const VERSIONES: &str = "versiones.json";
/// Registro de pendientes.
const REGISTRO: &str = "pendientes.reg";
/// El archivo de pendientes de antes, que se reescribía entero.
const PENDIENTES_VIEJO: &str = "pendientes.bin";
/// Marca al comienzo de cada entrada del registro.
const MARCA: [u8; 4] = *b"QL2P";
/// Etiqueta de la suma de comprobación de una entrada.
const ETIQUETA: &str = "QTC-L2-SERVICIO-PENDIENTE-v1";
/// Tope del largo de una entrada: una transacción firmada mide unos 7,5 KB.
const MAX_ENTRADA: usize = 64 * 1024;
/// Marca, largo y suma: lo que agrega cada entrada a la transacción.
const SOBRE: usize = 4 + 4 + 8;

/// Archivo de bloqueo de la carpeta de datos.
const BLOQUEO: &str = ".bloqueo";

/// La carpeta de datos del servicio. Mientras existe, tiene la carpeta bloqueada (un bloqueo
/// exclusivo del sistema sobre `.bloqueo`): otra instancia no puede abrirla. El sistema lo
/// suelta al terminar el proceso, también si se corta.
pub struct Disco {
    dir: PathBuf,
    _bloqueo: File,
    registro: Mutex<Registro>,
}

#[derive(Default)]
struct Registro {
    /// Abierto para añadir; `None` hasta la primera vez y después de reescribirlo.
    f: Option<File>,
    /// Una escritura falló y no se pudo deshacer: no se añade nada hasta reescribirlo, para no
    /// dejar una entrada a medias en el medio.
    roto: bool,
}

/// Suma de comprobación de una entrada: cubre el largo y la transacción.
fn suma(largo: &[u8; 4], datos: &[u8]) -> [u8; 8] {
    let h = tagged(ETIQUETA, &[largo, datos]);
    let mut s = [0u8; 8];
    s.copy_from_slice(&h.0[..8]);
    s
}

fn entrada(datos: &[u8]) -> Vec<u8> {
    let largo = u32::try_from(datos.len()).unwrap_or(u32::MAX).to_le_bytes();
    [&MARCA[..], &largo, datos, &suma(&largo, datos)].concat()
}

/// La entrada que empieza en `b`, si está completa y su suma coincide.
fn entrada_valida(b: &[u8]) -> Option<&[u8]> {
    if b.len() < SOBRE || b[..4] != MARCA {
        return None;
    }
    let largo = [b[4], b[5], b[6], b[7]];
    let n = u32::from_le_bytes(largo) as usize;
    if n > MAX_ENTRADA || b.len() < SOBRE + n {
        return None;
    }
    let datos = &b[8..8 + n];
    (b[8 + n..SOBRE + n] == suma(&largo, datos)).then_some(datos)
}

/// El aviso al descartar el final del registro.
fn aviso_descarte(n: usize, copia: &Path) -> String {
    format!(
        "{REGISTRO}: se descartan {n} bytes del final que no forman una entrada sana; copia \
         guardada en {}. Si vienen de un corte a mitad de escritura, no se había respondido \
         «aceptada»; si la última entrada se dañó después de escribirla, puede ser una \
         transacción ya aceptada: revise la copia",
        copia.display()
    )
}

/// Lo leído del registro: las transacciones y el largo de la parte sana.
struct Leido<'a> {
    entradas: Vec<&'a [u8]>,
    sano: usize,
}

/// Lee el registro. Si lo que sigue a la última entrada sana no contiene ninguna otra entrada
/// sana, es la escritura que un corte dejó a medias, y se descarta. Si contiene alguna, hay
/// daño en medio: error.
fn leer_registro(b: &[u8]) -> anyhow::Result<Leido<'_>> {
    let mut entradas = Vec::new();
    let mut pos = 0;
    while pos < b.len() {
        match entrada_valida(&b[pos..]) {
            Some(d) => {
                entradas.push(d);
                pos += SOBRE + d.len();
            }
            None => {
                let resto = &b[pos..];
                let mas_adelante = (1..resto.len())
                    .filter(|&i| resto[i..].starts_with(&MARCA))
                    .any(|i| entrada_valida(&resto[i..]).is_some());
                ensure!(
                    !mas_adelante,
                    "{REGISTRO} está dañado en el byte {pos} (después de {} entradas sanas), y \
                     hay entradas sanas más adelante: no se arranca para no perder \
                     transacciones aceptadas. Revise el archivo o restáurelo de una copia",
                    entradas.len()
                );
                break;
            }
        }
    }
    Ok(Leido {
        entradas,
        sano: pos,
    })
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
    /// Abre (o crea, solo para el usuario) la carpeta `dir` y la bloquea. Falla si otra
    /// instancia la tiene abierta.
    pub fn abrir(dir: &Path) -> anyhow::Result<Self> {
        fs::create_dir_all(dir.join("lotes"))
            .with_context(|| format!("no se pudo crear {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        let ruta = dir.join(BLOQUEO);
        let bloqueo = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&ruta)
            .with_context(|| format!("{}", ruta.display()))?;
        match bloqueo.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => bail!(
                "otra instancia ya usa la carpeta de datos {}: no se abre dos veces",
                dir.display()
            ),
            Err(fs::TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("no se pudo bloquear {}", ruta.display()));
            }
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            _bloqueo: bloqueo,
            registro: Mutex::new(Registro::default()),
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
    /// Los tiene todos en memoria a la vez: para arrancar, [`Disco::recorrer_lotes`].
    pub fn lotes(&self) -> anyhow::Result<Vec<Publicacion>> {
        let mut v = Vec::new();
        self.recorrer_lotes(|p, _| {
            v.push(p);
            Ok(())
        })?;
        Ok(v)
    }

    /// Pasa los lotes a `f` en orden, de a uno, sin tenerlos todos en memoria: el segundo
    /// argumento dice si es el último. Devuelve cuántos hay.
    ///
    /// Las mismas comprobaciones que [`Disco::lotes`]: falla si falta uno en el medio o alguno
    /// está mal formado. Como cuenta los archivos antes de leer, un hueco se ve en el primer
    /// lote que falta, antes de pasar los que siguen; los anteriores ya pasaron por `f`, así que
    /// el que llama no debe usar lo que armó si esto falla.
    pub fn recorrer_lotes(
        &self,
        mut f: impl FnMut(Publicacion, bool) -> anyhow::Result<()>,
    ) -> anyhow::Result<u64> {
        let hay = fs::read_dir(self.dir.join("lotes"))?
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
            .count() as u64;
        for n in 0..hay {
            let Some(b) = self.lote(n)? else {
                bail!(
                    "faltan lotes en {}: hay {hay} archivos y {n} seguidos desde el 0",
                    self.dir.display()
                );
            };
            let p = codigo::publicacion_de_bytes(&b)
                .with_context(|| format!("lote {n} mal formado"))?;
            f(p, n + 1 == hay)?;
        }
        Ok(hay)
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

    /// Reemplaza el lote `n` por otra versión del mismo lote (con otra transacción de la cadena
    /// base): el que llama ya comprobó que es el mismo lote y que es el último. Escribe en un
    /// temporal y renombra, así que un corte deja una de las dos versiones entera.
    pub fn reemplazar_lote(&self, n: u64, p: &Publicacion) -> anyhow::Result<()> {
        let ruta = self.ruta_lote(n);
        ensure!(ruta.exists(), "no hay lote {n} que reemplazar");
        escribir(&ruta, &codigo::publicacion_a_bytes(p))
    }

    /// Las versiones del último lote reemplazado, si hay.
    pub fn versiones(&self) -> anyhow::Result<Option<Vec<u8>>> {
        leer(&self.dir.join(VERSIONES))
    }

    /// Guarda las versiones del último lote reemplazado.
    pub fn guardar_versiones(&self, b: &[u8]) -> anyhow::Result<()> {
        escribir(&self.dir.join(VERSIONES), b)
    }

    /// Borra las versiones: el lote ya es firme.
    pub fn borrar_versiones(&self) -> anyhow::Result<()> {
        match fs::remove_file(self.dir.join(VERSIONES)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Transacciones pendientes guardadas. Lee el registro y, si no está, el archivo de antes.
    /// Una última entrada cortada se descarta; el que llama tiene que reescribir el registro
    /// con [`Disco::guardar_pendientes`] antes de añadir.
    pub fn pendientes(&self) -> anyhow::Result<Vec<Firmada>> {
        if let Some(b) = leer(&self.dir.join(REGISTRO))? {
            let l = leer_registro(&b)?;
            if l.sano < b.len() {
                let copia = self.guardar_descartado(&b[l.sano..])?;
                eprintln!("{}", aviso_descarte(b.len() - l.sano, &copia));
            }
            return l
                .entradas
                .into_iter()
                .map(codigo::firmada_de_bytes)
                .collect::<Result<_, _>>()
                .with_context(|| {
                    format!("{REGISTRO}: una entrada con la suma correcta no es una transacción")
                });
        }
        let Some(b) = leer(&self.dir.join(PENDIENTES_VIEJO))? else {
            return Ok(Vec::new());
        };
        partes(&b)
            .and_then(|v| v.into_iter().map(codigo::firmada_de_bytes).collect())
            .context("pendientes.bin mal formado")
    }

    /// Guarda `bytes` (el final descartado del registro) en un archivo nuevo de la carpeta,
    /// sincronizado, sin pisar copias anteriores. Devuelve su ruta.
    fn guardar_descartado(&self, bytes: &[u8]) -> anyhow::Result<PathBuf> {
        let hace = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        for n in 0..1000u32 {
            let ruta = self.dir.join(format!("{REGISTRO}.descartado-{hace}-{n}"));
            let mut f = match OpenOptions::new().write(true).create_new(true).open(&ruta) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!(
                            "no se pudo guardar la copia del final de {REGISTRO} en {}: no se \
                             arranca",
                            ruta.display()
                        )
                    });
                }
            };
            f.write_all(bytes)
                .and_then(|()| f.sync_all())
                .with_context(|| {
                    format!(
                        "no se pudo guardar la copia del final de {REGISTRO} en {}: no se arranca",
                        ruta.display()
                    )
                })?;
            #[cfg(unix)]
            File::open(&self.dir)?.sync_all()?;
            return Ok(ruta);
        }
        anyhow::bail!(
            "demasiadas copias del final de {REGISTRO} en {}",
            self.dir.display()
        )
    }

    /// Reescribe el registro entero con `v` (al armar un lote y al arrancar), y borra el archivo
    /// de antes si queda.
    pub fn guardar_pendientes(&self, v: &[Firmada]) -> anyhow::Result<()> {
        let mut abierto = self
            .registro
            .lock()
            .map_err(|_| anyhow::anyhow!("registro de pendientes envenenado"))?;
        // El archivo abierto deja de ser el registro al renombrar: se vuelve a abrir al añadir.
        abierto.f = None;
        let b: Vec<u8> = v
            .iter()
            .flat_map(|t| entrada(&codigo::firmada_a_bytes(t)))
            .collect();
        escribir(&self.dir.join(REGISTRO), &b)?;
        abierto.roto = false;
        let viejo = self.dir.join(PENDIENTES_VIEJO);
        if viejo.exists() {
            fs::remove_file(&viejo)?;
        }
        Ok(())
    }

    /// Añade una transacción al final del registro y la sincroniza: cuando vuelve `Ok`, ya está
    /// en disco.
    pub fn anadir_pendiente(&self, t: &Firmada) -> anyhow::Result<()> {
        self.anadir_pendiente_con(t, |f, b| f.write_all(b).and_then(|()| f.sync_data()))
    }

    /// [`Disco::anadir_pendiente`] con la escritura dada (las pruebas la hacen fallar a medias).
    fn anadir_pendiente_con(
        &self,
        t: &Firmada,
        escribir_y_sincronizar: impl FnOnce(&mut File, &[u8]) -> std::io::Result<()>,
    ) -> anyhow::Result<()> {
        let mut abierto = self
            .registro
            .lock()
            .map_err(|_| anyhow::anyhow!("registro de pendientes envenenado"))?;
        ensure!(
            !abierto.roto,
            "{REGISTRO} quedó con una escritura a medias: no se aceptan transacciones hasta el \
             próximo lote, que lo reescribe"
        );
        if abierto.f.is_none() {
            let ruta = self.dir.join(REGISTRO);
            let nuevo = !ruta.exists();
            // Sin `append`: en Windows quita el permiso de escritura que necesita `set_len` para
            // deshacer. Se abre para escribir y cada entrada va al final (`seek` abajo); un solo
            // proceso usa la carpeta (`.bloqueo`) y el mutex ordena las escrituras.
            let f = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&ruta)
                .with_context(|| format!("{}", ruta.display()))?;
            // Un archivo recién creado queda en disco al sincronizar la carpeta (ver `escribir`).
            #[cfg(unix)]
            if nuevo {
                File::open(&self.dir)?.sync_all()?;
            }
            #[cfg(not(unix))]
            let _ = nuevo;
            abierto.f = Some(f);
        }
        let Some(f) = abierto.f.as_mut() else {
            anyhow::bail!("registro de pendientes sin abrir");
        };
        let largo = f.seek(SeekFrom::End(0))?;
        let r = escribir_y_sincronizar(f, &entrada(&codigo::firmada_a_bytes(t)));
        if r.is_err() {
            // Pudo quedar una entrada a medias: se corta el archivo donde estaba. Si ni eso se
            // puede, no se añade nada más hasta reescribirlo.
            let deshecho = f.set_len(largo).and_then(|()| f.sync_data()).is_ok();
            abierto.f = None;
            abierto.roto = !deshecho;
        }
        r.with_context(|| format!("no se pudo guardar en {REGISTRO}"))
    }

    /// La propuesta de lote que espera firmas de los miembros, si hay.
    pub fn propuesta(&self) -> anyhow::Result<Option<Vec<u8>>> {
        leer(&self.dir.join(PROPUESTA))
    }

    /// Guarda la propuesta de lote que se va a pedir firmar.
    pub fn guardar_propuesta(&self, b: &[u8]) -> anyhow::Result<()> {
        escribir(&self.dir.join(PROPUESTA), b)
    }

    /// Borra la propuesta: ya se publicó, o ya no corresponde.
    pub fn borrar_propuesta(&self) -> anyhow::Result<()> {
        match fs::remove_file(self.dir.join(PROPUESTA)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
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
    fn propuesta_ida_y_vuelta_y_borrar_dos_veces() {
        let t = tmp("prop");
        let d = Disco::abrir(&t.0).unwrap();
        assert_eq!(d.propuesta().unwrap(), None);
        // Borrar sin que exista no es un error (ya se publicó o no hubo).
        d.borrar_propuesta().unwrap();
        d.guardar_propuesta(b"{\"lote\":3}").unwrap();
        assert_eq!(
            d.propuesta().unwrap().as_deref(),
            Some(&b"{\"lote\":3}"[..])
        );
        d.borrar_propuesta().unwrap();
        assert_eq!(d.propuesta().unwrap(), None);
        d.borrar_propuesta().unwrap();
    }

    #[test]
    fn un_registro_sano_no_deja_copia_de_descarte() {
        let t = tmp("sano");
        let d = Disco::abrir(&t.0).unwrap();
        for n in 0..3 {
            d.anadir_pendiente(&pendiente(n)).unwrap();
        }
        drop(d);
        let d = Disco::abrir(&t.0).unwrap();
        assert_eq!(d.pendientes().unwrap().len(), 3);
        let copias = fs::read_dir(&t.0)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains("descartado")
            })
            .count();
        assert_eq!(copias, 0);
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
        // Recorriéndolos, igual, y sin pasar ninguno: el hueco se ve antes del lote 1, y el 0
        // está mal formado.
        let mut vistos = 0;
        assert!(
            d.recorrer_lotes(|_, _| {
                vistos += 1;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(vistos, 0);
    }

    fn pendiente(n: u8) -> Firmada {
        Firmada {
            tx: quantic_l2_federada::Tx::Deposito {
                a: Hash48([n; 48]),
                origen: OutPoint {
                    txid: Hash48([n.wrapping_add(1); 48]),
                    vout: u32::from(n),
                },
                monto: 1_000 + u64::from(n),
            },
            firma: None,
        }
    }

    #[test]
    fn registro_ida_y_vuelta_y_archivo_de_antes() {
        let t = tmp("reg");
        let d = Disco::abrir(&t.0).unwrap();
        // El archivo de antes se lee una vez y desaparece al reescribir.
        let viejo: Vec<Firmada> = (0..3).map(pendiente).collect();
        fs::write(
            t.0.join(PENDIENTES_VIEJO),
            lista(viejo.iter().map(codigo::firmada_a_bytes)),
        )
        .unwrap();
        assert_eq!(d.pendientes().unwrap(), viejo);
        d.guardar_pendientes(&viejo).unwrap();
        assert!(!t.0.join(PENDIENTES_VIEJO).exists());
        for n in 3..6 {
            d.anadir_pendiente(&pendiente(n)).unwrap();
        }
        let todas: Vec<Firmada> = (0..6).map(pendiente).collect();
        assert_eq!(d.pendientes().unwrap(), todas);
        // Reescribir deja solo lo dado, y se puede seguir añadiendo.
        d.guardar_pendientes(&todas[4..]).unwrap();
        d.anadir_pendiente(&pendiente(9)).unwrap();
        assert_eq!(
            d.pendientes().unwrap(),
            vec![pendiente(4), pendiente(5), pendiente(9)]
        );
    }

    /// También en Windows: una escritura que falla a medias se deshace (el archivo queda como
    /// estaba), la siguiente se acepta, y al reabrir están todas las aceptadas y ninguna más.
    #[test]
    fn una_escritura_a_medias_se_deshace_y_se_sigue_aceptando() {
        let t = tmp("medias");
        let ruta = t.0.join(REGISTRO);
        {
            let d = Disco::abrir(&t.0).unwrap();
            for n in 0..3 {
                d.anadir_pendiente(&pendiente(n)).unwrap();
            }
            let antes = fs::read(&ruta).unwrap();
            let r = d.anadir_pendiente_con(&pendiente(9), |f, b| {
                f.write_all(&b[..b.len() / 2])?;
                f.sync_data()?;
                Err(std::io::Error::other("disco lleno"))
            });
            assert!(r.is_err(), "no se responde «aceptada»");
            assert_eq!(fs::read(&ruta).unwrap(), antes, "no se deshizo");
            assert!(!d.registro.lock().unwrap().roto);
            // La siguiente se acepta, y otra más con el archivo ya abierto.
            d.anadir_pendiente(&pendiente(3)).unwrap();
            d.anadir_pendiente(&pendiente(4)).unwrap();
            assert_eq!(
                d.pendientes().unwrap(),
                (0..5).map(pendiente).collect::<Vec<_>>()
            );
        }
        let d = Disco::abrir(&t.0).unwrap();
        assert_eq!(
            d.pendientes().unwrap(),
            (0..5).map(pendiente).collect::<Vec<_>>()
        );
        // Una que falla antes de escribir nada tampoco deja rastro.
        let antes = fs::read(&ruta).unwrap();
        let r = d.anadir_pendiente_con(&pendiente(8), |_, _| Err(std::io::Error::other("no")));
        assert!(r.is_err());
        assert_eq!(fs::read(&ruta).unwrap(), antes);
        d.anadir_pendiente(&pendiente(5)).unwrap();
        drop(d);
        let d = Disco::abrir(&t.0).unwrap();
        assert_eq!(
            d.pendientes().unwrap(),
            (0..6).map(pendiente).collect::<Vec<_>>()
        );
    }

    #[test]
    fn un_corte_a_mitad_de_escritura_no_pierde_ninguna_aceptada() {
        let t = tmp("corte");
        let ruta = t.0.join(REGISTRO);
        let aceptadas: Vec<Firmada> = (0..5).map(pendiente).collect();
        {
            let d = Disco::abrir(&t.0).unwrap();
            for p in &aceptadas {
                // Cuando vuelve Ok se responde «aceptada».
                d.anadir_pendiente(p).unwrap();
            }
        }
        let sanas = fs::read(&ruta).unwrap();
        let sexta = entrada(&codigo::firmada_a_bytes(&pendiente(5)));
        let mut restos: Vec<Vec<u8>> = (1..sexta.len()).map(|k| sexta[..k].to_vec()).collect();
        // Lo que puede dejar un corte en algunos sistemas de archivos: ceros, o la entrada
        // entera con datos que no llegaron.
        restos.push(vec![0; 3]);
        restos.push(vec![0; sexta.len() + 100]);
        let mut rota = sexta.clone();
        rota[20] ^= 0xFF;
        restos.push(rota);
        for resto in restos {
            fs::write(&ruta, [&sanas[..], &resto].concat()).unwrap();
            let d = Disco::abrir(&t.0).unwrap();
            let copias_antes = copias(&t.0);
            assert_eq!(
                d.pendientes().unwrap(),
                aceptadas,
                "resto de {}",
                resto.len()
            );
            // Lo descartado queda en una copia nueva, con los bytes exactos.
            let nuevas: Vec<_> = copias(&t.0)
                .into_iter()
                .filter(|c| !copias_antes.contains(c))
                .collect();
            assert_eq!(nuevas.len(), 1);
            assert_eq!(fs::read(&nuevas[0]).unwrap(), resto);
            // Al arrancar se reescribe, y después se puede seguir añadiendo.
            d.guardar_pendientes(&aceptadas).unwrap();
            d.anadir_pendiente(&pendiente(5)).unwrap();
            let mut seis = aceptadas.clone();
            seis.push(pendiente(5));
            assert_eq!(d.pendientes().unwrap(), seis);
        }
    }

    fn copias(dir: &Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&format!("{REGISTRO}.descartado-")))
            })
            .collect();
        v.sort();
        v
    }

    /// Sin tiras de espacios ni saltos de línea en medio de una frase.
    fn bien_escrito(m: &str) {
        assert!(!m.contains("  ") && !m.contains('\n'), "{m:?}");
    }

    #[test]
    fn la_ultima_entrada_danada_se_descarta_y_su_copia_conserva_los_bytes() {
        let t = tmp("ultima");
        let ruta = t.0.join(REGISTRO);
        let d = Disco::abrir(&t.0).unwrap();
        for n in 0..4 {
            d.anadir_pendiente(&pendiente(n)).unwrap();
        }
        let mut b = fs::read(&ruta).unwrap();
        let largo = b.len() / 4;
        let ultima = b.len() - largo;
        // Un byte cambiado en los datos de la última entrada, completa.
        b[ultima + 40] ^= 0x10;
        let esperado = b[ultima..].to_vec();
        fs::write(&ruta, &b).unwrap();
        assert_eq!(
            d.pendientes().unwrap(),
            (0..3).map(pendiente).collect::<Vec<_>>()
        );
        let c = copias(&t.0);
        assert_eq!(c.len(), 1);
        assert_eq!(fs::read(&c[0]).unwrap(), esperado);
        // Una segunda lectura no pisa la primera copia.
        assert_eq!(d.pendientes().unwrap().len(), 3);
        assert_eq!(copias(&t.0).len(), 2);
        assert_eq!(fs::read(&c[0]).unwrap(), esperado);
        // El aviso nombra la copia y no afirma que no se había respondido.
        let aviso = aviso_descarte(esperado.len(), &c[0]);
        bien_escrito(&aviso);
        assert!(aviso.contains(&c[0].display().to_string()));
        assert!(aviso.contains("puede ser una transacción ya aceptada"));
    }

    #[cfg(unix)]
    #[test]
    fn si_no_se_puede_guardar_la_copia_no_arranca() {
        use std::os::unix::fs::PermissionsExt;
        let t = tmp("sincopia");
        let ruta = t.0.join(REGISTRO);
        let d = Disco::abrir(&t.0).unwrap();
        d.anadir_pendiente(&pendiente(0)).unwrap();
        let mut b = fs::read(&ruta).unwrap();
        b.extend_from_slice(&[1, 2, 3]);
        fs::write(&ruta, &b).unwrap();
        fs::set_permissions(&t.0, fs::Permissions::from_mode(0o500)).unwrap();
        // Como superusuario la carpeta sigue escribible: ahí no hay nada que probar.
        let escribible = File::create(t.0.join("prueba")).is_ok();
        let r = d.pendientes();
        fs::set_permissions(&t.0, fs::Permissions::from_mode(0o700)).unwrap();
        if !escribible {
            let e = format!("{:#}", r.unwrap_err());
            assert!(e.contains("no se arranca"), "{e}");
            bien_escrito(&e);
        }
    }

    #[test]
    fn un_dano_en_medio_detiene_con_un_error_claro() {
        let t = tmp("dano");
        let ruta = t.0.join(REGISTRO);
        let d = Disco::abrir(&t.0).unwrap();
        for n in 0..5 {
            d.anadir_pendiente(&pendiente(n)).unwrap();
        }
        let sanas = fs::read(&ruta).unwrap();
        let largo = sanas.len() / 5;
        let mut casos = Vec::new();
        // Un byte cambiado en la tercera entrada: en la marca, el largo, los datos o la suma.
        for i in [0, 5, 30, largo - 1] {
            let mut b = sanas.clone();
            b[2 * largo + i] ^= 0x01;
            casos.push(b);
        }
        // Una entrada cortada en el medio, con otras sanas detrás.
        casos.push([&sanas[..2 * largo + 10], &sanas[3 * largo..]].concat());
        for b in casos {
            fs::write(&ruta, &b).unwrap();
            let e = format!("{:#}", d.pendientes().unwrap_err());
            assert!(e.contains("dañado en el byte"), "{e}");
            assert!(e.contains("después de 2 entradas sanas"), "{e}");
            bien_escrito(&e);
        }
    }

    #[test]
    fn dos_instancias_no_abren_la_misma_carpeta() {
        let t = tmp("bloqueo");
        let a = Disco::abrir(&t.0).unwrap();
        let e = format!("{:#}", Disco::abrir(&t.0).err().unwrap());
        assert!(e.contains("otra instancia ya usa la carpeta"), "{e}");
        // Al soltarla, se puede volver a abrir.
        drop(a);
        let b = Disco::abrir(&t.0).unwrap();
        b.anadir_pendiente(&pendiente(1)).unwrap();
        assert_eq!(b.pendientes().unwrap(), vec![pendiente(1)]);
    }
}
