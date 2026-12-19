//! Topes que sobreviven a un reinicio: un envío por dirección y por IP en la espera
//! configurada, y un total en 24 h.
//!
//! Cada envío se anota en disco **antes** de difundirlo. Si el proceso muere a medias, el envío
//! cuenta aunque no haya salido: nunca al revés. De la IP y de la dirección solo se guarda un
//! HMAC con una sal propia de este faucet, y se borra al vencer.
use std::{
    fs::{File, OpenOptions},
    io::Write,
    net::IpAddr,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail, ensure};
use hmac::Mac;
use quantic_primitives::Hash48;
use quantic_web::bytes_ip;
use serde::{Deserialize, Serialize};

use crate::hmac;

/// Ventana del tope global (segundos).
pub const DIA: u64 = 86_400;

/// Por qué no se envía.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rechazo {
    /// Esa dirección ya recibió.
    Direccion,
    /// Esa IP ya pidió.
    Ip,
    /// Se repartió el tope de 24 h.
    TopeDiario,
}

/// Lo que se configura.
#[derive(Clone, Copy)]
pub struct Topes {
    /// Monto por envío.
    pub monto: u64,
    /// Total en 24 h.
    pub tope_diario: u64,
    /// Espera por dirección y por IP (segundos, al menos un día).
    pub espera: u64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envio {
    hora: u64,
    ip: String,
    direccion: String,
    monto: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archivo {
    version: u32,
    red: String,
    sal: String,
    envios: Vec<Envio>,
}

/// Un envío anotado, para poder deshacerlo si no llegó a difundirse.
pub struct Reserva(Envio);

/// Topes con su archivo.
pub struct Limites {
    carpeta: PathBuf,
    // Mientras vive, ningún otro proceso usa la misma carpeta.
    _candado: File,
    topes: Topes,
    sal: [u8; 32],
    datos: Archivo,
}

fn seudonimo(sal: &[u8; 32], clase: &[u8], dato: &[u8]) -> String {
    hex::encode(hmac(sal, &[clase, dato]).finalize().into_bytes())
}

impl Limites {
    /// Abre (o crea) los topes de `red` en `carpeta`. Un archivo ilegible o de otra red no se
    /// pisa: falla, porque empezar de cero levantaría los topes.
    pub fn abrir(carpeta: &Path, red: &str, topes: Topes) -> anyhow::Result<Self> {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(carpeta)
            .with_context(|| format!("no se pudo crear {}", carpeta.display()))?;
        let candado = privado(OpenOptions::new().write(true).create(true))
            .open(carpeta.join("candado"))
            .context("no se pudo abrir el candado de los topes")?;
        if candado.try_lock().is_err() {
            bail!("{} ya la usa otro faucet", carpeta.display());
        }
        let ruta = carpeta.join("topes.json");
        let nuevo = !ruta.exists();
        let datos = if nuevo {
            Archivo {
                version: 1,
                red: red.into(),
                sal: hex::encode(quantic_crypto::rng::array::<32>()?),
                envios: Vec::new(),
            }
        } else {
            let t = std::fs::read_to_string(&ruta)?;
            let a: Archivo = serde_json::from_str(&t)
                .with_context(|| format!("{} está dañado: no se pisa", ruta.display()))?;
            ensure!(a.version == 1, "{}: versión desconocida", ruta.display());
            ensure!(a.red == red, "{} es de {}", ruta.display(), a.red);
            a
        };
        let mut sal = [0u8; 32];
        hex::decode_to_slice(&datos.sal, &mut sal)
            .with_context(|| format!("{}: sal inválida", ruta.display()))?;
        let l = Self {
            carpeta: carpeta.into(),
            _candado: candado,
            topes,
            sal,
            datos,
        };
        if nuevo {
            l.guardar()?;
        }
        Ok(l)
    }

    /// Seudónimo de una IP.
    pub fn ip(&self, ip: IpAddr) -> String {
        seudonimo(&self.sal, b"ip", &bytes_ip(ip))
    }

    /// Como [`Self::ip`], para usarlo sin tener los topes a mano.
    pub fn seudonimos(&self) -> Box<dyn Fn(IpAddr) -> String + Send + Sync> {
        let sal = self.sal;
        Box::new(move |ip| seudonimo(&sal, b"ip", &bytes_ip(ip)))
    }

    /// Escribe el archivo entero y lo cambia por el anterior de una vez.
    fn guardar(&self) -> anyhow::Result<()> {
        let tmp = self.carpeta.join("topes.json.nuevo");
        let mut f = privado(OpenOptions::new().write(true).create(true).truncate(true))
            .open(&tmp)
            .context("no se pudieron guardar los topes")?;
        f.write_all(&serde_json::to_vec(&self.datos)?)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, self.carpeta.join("topes.json"))?;
        #[cfg(unix)]
        File::open(&self.carpeta)?.sync_all()?;
        Ok(())
    }

    /// Anota un envío a `direccion` pedido por `ip` (ya como seudónimo), o dice por qué no. Si no
    /// se puede guardar, falla y no queda anotado: no se debe enviar.
    pub fn reservar(
        &mut self,
        ahora: u64,
        ip: &str,
        direccion: &Hash48,
    ) -> anyhow::Result<Result<Reserva, Rechazo>> {
        let direccion = seudonimo(&self.sal, b"direccion", &direccion.0);
        // Con el reloj atrasado la resta da 0: lo anotado «en el futuro» sigue contando.
        let vigente = |e: &&Envio, plazo: u64| ahora.saturating_sub(e.hora) < plazo;
        let espera = self.topes.espera;
        let mut previos = self.datos.envios.iter().filter(|e| vigente(e, espera));
        if previos.clone().any(|e| e.direccion == direccion) {
            return Ok(Err(Rechazo::Direccion));
        }
        if previos.any(|e| e.ip == ip) {
            return Ok(Err(Rechazo::Ip));
        }
        let hoy = self.datos.envios.iter().filter(|e| vigente(e, DIA));
        let repartido = hoy.fold(0u64, |t, e| t.saturating_add(e.monto));
        if repartido.saturating_add(self.topes.monto) > self.topes.tope_diario {
            return Ok(Err(Rechazo::TopeDiario));
        }
        let e = Envio {
            hora: ahora,
            ip: ip.into(),
            direccion,
            monto: self.topes.monto,
        };
        self.datos.envios.push(e.clone());
        if let Err(error) = self.guardar() {
            self.datos.envios.pop();
            return Err(error);
        }
        Ok(Ok(Reserva(e)))
    }

    /// Deshace una reserva que **seguro** no se difundió.
    pub fn liberar(&mut self, r: Reserva) -> anyhow::Result<()> {
        self.datos.envios.retain(|e| *e != r.0);
        self.guardar()
    }

    /// Borra lo vencido.
    pub fn limpiar(&mut self, ahora: u64) -> anyhow::Result<()> {
        let plazo = self.topes.espera.max(DIA);
        let antes = self.datos.envios.len();
        self.datos
            .envios
            .retain(|e| ahora.saturating_sub(e.hora) < plazo);
        if self.datos.envios.len() != antes {
            self.guardar()?;
        }
        Ok(())
    }
}

/// En Unix, los archivos nuevos nacen 0600.
fn privado(o: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(o, 0o600);
    o
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const TOPES: Topes = Topes {
        monto: 10,
        tope_diario: 30,
        espera: DIA,
    };

    fn carpeta(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("faucet-topes-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn dir(b: u8) -> Hash48 {
        Hash48([b; 48])
    }

    #[test]
    fn direccion_ip_y_tope_global_sobreviven_al_reinicio() {
        let d = carpeta("reinicio");
        let ip = |l: &Limites, s: &str| l.ip(s.parse().unwrap());
        let t0 = 1_000_000;
        let a = {
            let mut l = Limites::abrir(&d, "regtest", TOPES).unwrap();
            assert!(
                Limites::abrir(&d, "regtest", TOPES).is_err(),
                "dos a la vez"
            );
            let a = ip(&l, "192.0.2.1");
            assert!(l.reservar(t0, &a, &dir(1)).unwrap().is_ok());
            a
        };
        let mut l = Limites::abrir(&d, "regtest", TOPES).unwrap();
        assert_eq!(a, ip(&l, "192.0.2.1"), "la sal se conserva");
        let (b, c, e) = (
            ip(&l, "192.0.2.2"),
            ip(&l, "192.0.2.3"),
            ip(&l, "192.0.2.4"),
        );
        let mut pedir = |t, ip: &str, n| l.reservar(t, ip, &dir(n)).unwrap().err();
        assert_eq!(pedir(t0 + 1, &b, 1), Some(Rechazo::Direccion));
        assert_eq!(pedir(t0 + DIA - 1, &a, 2), Some(Rechazo::Ip));
        // Un reloj atrasado no levanta el tope.
        assert_eq!(pedir(5, &a, 2), Some(Rechazo::Ip));
        assert_eq!(pedir(t0 + 1, &b, 2), None);
        assert_eq!(pedir(t0 + 1, &c, 3), None);
        assert_eq!(pedir(t0 + 2, &e, 4), Some(Rechazo::TopeDiario));
        // Al vencer el primero, vuelve a haber lugar, también para el mismo visitante.
        assert_eq!(pedir(t0 + DIA, &a, 1), None);
        drop(l);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn liberar_y_limpiar() {
        let d = carpeta("liberar");
        let mut l = Limites::abrir(&d, "regtest", TOPES).unwrap();
        let Ok(r) = l.reservar(100, "x", &dir(1)).unwrap() else {
            panic!()
        };
        l.liberar(r).unwrap();
        assert!(l.reservar(101, "x", &dir(1)).unwrap().is_ok());
        l.limpiar(101 + DIA - 1).unwrap();
        assert_eq!(l.datos.envios.len(), 1);
        l.limpiar(101 + DIA).unwrap();
        let t = std::fs::read_to_string(d.join("topes.json")).unwrap();
        assert!(t.contains("\"envios\":[]"), "{t}");
        drop(l);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn un_archivo_danado_o_de_otra_red_no_se_pisa() {
        let d = carpeta("danado");
        drop(Limites::abrir(&d, "regtest", TOPES).unwrap());
        assert!(Limites::abrir(&d, "testnet", TOPES).is_err());
        let f = d.join("topes.json");
        std::fs::write(&f, "{").unwrap();
        assert!(Limites::abrir(&d, "regtest", TOPES).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
