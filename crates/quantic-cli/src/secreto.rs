//! Frase de recuperación, contraseña BIP-39 y otros secretos: de dónde se leen.
//!
//! * **Terminal (por defecto):** se piden sin eco en la terminal (`/dev/tty` en Unix, la
//!   consola en Windows), nunca por la entrada estándar, que queda para la confirmación de
//!   `enviar`. Sin terminal, falla.
//! * **Archivo privado:** solo en Unix. El archivo tiene que ser un archivo normal (no un
//!   enlace), del usuario que corre el programa y con permisos 0600 o 0400 (nadie más puede
//!   leerlo ni escribirlo); si no, se niega a leerlo.
//! * **`QUANTIC_MNEMONIC`:** solo con [`FuenteFrase::EntornoDePruebas`] (un flag explícito), y
//!   con un aviso: el entorno de un proceso lo ven sus hijos, `/proc/<pid>/environ` y, con
//!   `docker exec -e`, los argumentos del proceso.
//!
//! Todo lo leído vuelve en [`Zeroizing`]: se borra de la memoria al soltarlo.
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

/// Variable de entorno con la frase, solo para pruebas.
pub const ENV_FRASE: &str = "QUANTIC_MNEMONIC";
/// Tope de un archivo secreto: una frase de 24 palabras ocupa menos de 250 bytes.
pub const MAX_ARCHIVO_SECRETO: u64 = 4096;

/// De dónde se lee la frase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FuenteFrase {
    /// Pedida sin eco en la terminal.
    Terminal,
    /// Archivo privado (0600 o 0400, del usuario).
    Archivo(PathBuf),
    /// `QUANTIC_MNEMONIC`, solo para pruebas.
    EntornoDePruebas,
}

/// De dónde se lee la contraseña BIP-39 (opcional: sin ella, la contraseña es vacía).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FuenteContrasena {
    /// Sin contraseña.
    Ninguna,
    /// Pedida sin eco en la terminal.
    Terminal,
    /// Archivo privado (0600 o 0400, del usuario).
    Archivo(PathBuf),
}

/// Aviso que se muestra al usar `QUANTIC_MNEMONIC`.
pub const AVISO_ENTORNO: &str = "AVISO: la frase se lee de QUANTIC_MNEMONIC (solo para pruebas). \
    El entorno lo heredan los procesos hijos y se puede leer en /proc/<pid>/environ: no lo use \
    con fondos reales.";

/// Aviso cuando `QUANTIC_MNEMONIC` está definida pero no se pidió usarla.
pub const AVISO_ENTORNO_IGNORADO: &str = "AVISO: QUANTIC_MNEMONIC está definida pero se ignora \
    (solo se usa con --frase-del-entorno-para-pruebas). Bórrela del entorno: unset \
    QUANTIC_MNEMONIC";

/// Comprueba que `path` es un archivo secreto aceptable y lo lee tal cual (sin recortar).
///
/// Unix: archivo normal (no enlace simbólico), del usuario efectivo, permisos 0600 o 0400 y
/// como mucho [`MAX_ARCHIVO_SECRETO`] bytes. En otros sistemas no se pueden comprobar los
/// permisos así, y se niega.
pub fn leer_archivo_privado(path: &Path) -> anyhow::Result<Zeroizing<String>> {
    #[cfg(unix)]
    {
        use std::{io::Read, os::unix::fs::MetadataExt};
        let ruta = path.display();
        let meta = std::fs::symlink_metadata(path)
            .map_err(|e| anyhow::anyhow!("no se pudo leer {ruta}: {e}"))?;
        if meta.file_type().is_symlink() {
            anyhow::bail!("{ruta} es un enlace simbólico: use la ruta del archivo");
        }
        if !meta.is_file() {
            anyhow::bail!("{ruta} no es un archivo");
        }
        let yo = rustix::process::geteuid().as_raw();
        if meta.uid() != yo {
            anyhow::bail!(
                "{ruta} es de otro usuario (uid {}, usted es {yo}): no se lee",
                meta.uid()
            );
        }
        let modo = meta.mode() & 0o7777;
        if modo != 0o600 && modo != 0o400 {
            anyhow::bail!(
                "{ruta} tiene permisos {modo:04o}: se exige 0600 (o 0400), que nadie más pueda \
                 leerlo. Corríjalo con: chmod 600 {ruta}"
            );
        }
        if meta.len() > MAX_ARCHIVO_SECRETO {
            anyhow::bail!("{ruta} es demasiado grande para un secreto");
        }
        let mut f = std::fs::File::open(path)?;
        let mut s = Zeroizing::new(String::new());
        f.by_ref()
            .take(MAX_ARCHIVO_SECRETO + 1)
            .read_to_string(&mut s)
            .map_err(|e| anyhow::anyhow!("no se pudo leer {ruta}: {e}"))?;
        // El archivo pudo cambiar entre la comprobación y la lectura.
        if s.len() as u64 > MAX_ARCHIVO_SECRETO {
            anyhow::bail!("{ruta} es demasiado grande para un secreto");
        }
        Ok(s)
    }
    #[cfg(not(unix))]
    {
        anyhow::bail!(
            "{}: leer secretos de un archivo solo está disponible en Unix, donde se pueden \
             exigir permisos 0600. Escriba la frase cuando se la pida",
            path.display()
        )
    }
}

/// Escribe `contenido` en un archivo **nuevo** con permisos 0600 (falla si ya existe). Solo Unix.
pub fn escribir_archivo_privado_nuevo(path: &Path, contenido: &str) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| anyhow::anyhow!("no se pudo crear {} ({e})", path.display()))?;
        f.write_all(contenido.as_bytes())?;
        f.sync_all()?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = contenido;
        anyhow::bail!(
            "{}: escribir secretos en un archivo solo está disponible en Unix, donde se pueden \
             exigir permisos 0600",
            path.display()
        )
    }
}

/// Pide un secreto sin eco en la terminal. Sin terminal, falla y sugiere `alternativa`.
pub fn pedir_sin_eco(prompt: &str, alternativa: &str) -> anyhow::Result<Zeroizing<String>> {
    let s = rpassword::prompt_password(prompt).map_err(|e| {
        anyhow::anyhow!(
            "no se pudo pedir sin eco en la terminal ({e}). Sin terminal: {alternativa}"
        )
    })?;
    let s = Zeroizing::new(s);
    Ok(Zeroizing::new(s.trim().to_string()))
}

/// Lee la frase de `fuente`. `entorno`: el valor de `QUANTIC_MNEMONIC` (se pasa aparte para
/// poder probarlo sin tocar el entorno del proceso). `aviso` recibe los avisos para el usuario.
pub fn frase_de(
    fuente: &FuenteFrase,
    entorno: Option<Zeroizing<String>>,
    aviso: &mut dyn FnMut(&str),
) -> anyhow::Result<Zeroizing<String>> {
    let f = match fuente {
        FuenteFrase::EntornoDePruebas => {
            aviso(AVISO_ENTORNO);
            entorno.ok_or_else(|| {
                anyhow::anyhow!(
                    "--frase-del-entorno-para-pruebas: QUANTIC_MNEMONIC no está definida"
                )
            })?
        }
        otra => {
            if entorno.is_some() {
                aviso(AVISO_ENTORNO_IGNORADO);
            }
            match otra {
                FuenteFrase::Archivo(p) => {
                    Zeroizing::new(leer_archivo_privado(p)?.trim().to_string())
                }
                _ => pedir_sin_eco(
                    "Frase de recuperación (24 palabras; no se muestra): ",
                    "--frase-archivo <archivo con permisos 0600>",
                )?,
            }
        }
    };
    if f.trim().is_empty() {
        anyhow::bail!("la frase está vacía");
    }
    Ok(f)
}

/// Lee la frase: [`frase_de`] con el entorno real y los avisos en stderr.
pub fn frase(fuente: &FuenteFrase) -> anyhow::Result<Zeroizing<String>> {
    let entorno = std::env::var(ENV_FRASE).ok().map(Zeroizing::new);
    frase_de(fuente, entorno, &mut |a| eprintln!("{a}"))
}

/// Lee la contraseña BIP-39 (vacía con [`FuenteContrasena::Ninguna`]).
pub fn contrasena(fuente: &FuenteContrasena) -> anyhow::Result<Zeroizing<String>> {
    match fuente {
        FuenteContrasena::Ninguna => Ok(Zeroizing::new(String::new())),
        // Solo se quita el salto de línea final: los espacios de una contraseña cuentan.
        FuenteContrasena::Archivo(p) => {
            let c = leer_archivo_privado(p)?;
            let sin = c.strip_suffix('\n').unwrap_or(&c);
            let sin = sin.strip_suffix('\r').unwrap_or(sin);
            Ok(Zeroizing::new(sin.to_string()))
        }
        FuenteContrasena::Terminal => {
            let c = rpassword::prompt_password("Contraseña BIP-39 (no se muestra): ")
                .map_err(|e| anyhow::anyhow!("no se pudo pedir la contraseña sin eco ({e})"))?;
            // Sin `trim`: los espacios de una contraseña cuentan (BIP-39 la normaliza en NFKD).
            Ok(Zeroizing::new(c))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn z(s: &str) -> Option<Zeroizing<String>> {
        Some(Zeroizing::new(s.to_string()))
    }

    #[test]
    fn entorno_solo_con_el_flag_y_con_aviso() {
        let mut avisos = Vec::new();
        let f = frase_de(&FuenteFrase::EntornoDePruebas, z("a b c"), &mut |a| {
            avisos.push(a.to_string())
        })
        .unwrap();
        assert_eq!(f.as_str(), "a b c");
        assert_eq!(avisos, [AVISO_ENTORNO]);
        let e = frase_de(&FuenteFrase::EntornoDePruebas, None, &mut |_| {}).unwrap_err();
        assert!(e.to_string().contains("no está definida"), "{e}");
    }

    #[cfg(unix)]
    fn archivo(nombre: &str, contenido: &str, modo: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("quantic-secreto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(nombre);
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, contenido).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(modo)).unwrap();
        p
    }

    /// Con `QUANTIC_MNEMONIC` definida pero sin el flag, se avisa y se usa el archivo.
    #[cfg(unix)]
    #[test]
    fn entorno_sin_flag_se_ignora_con_aviso() {
        let p = archivo("ignora", "uno dos\n", 0o600);
        let mut avisos = Vec::new();
        let f = frase_de(&FuenteFrase::Archivo(p), z("del entorno"), &mut |a| {
            avisos.push(a.to_string())
        })
        .unwrap();
        assert_eq!(f.as_str(), "uno dos");
        assert_eq!(avisos, [AVISO_ENTORNO_IGNORADO]);
    }

    #[cfg(unix)]
    #[test]
    fn archivo_solo_con_permisos_privados() {
        for modo in [0o600, 0o400] {
            let p = archivo(&format!("ok{modo:o}"), "  frase  \n", modo);
            assert_eq!(leer_archivo_privado(&p).unwrap().as_str(), "  frase  \n");
        }
        for modo in [0o644, 0o640, 0o604, 0o660, 0o700, 0o666, 0o200, 0o4600] {
            let p = archivo(&format!("mal{modo:o}"), "frase", modo);
            let e = leer_archivo_privado(&p).unwrap_err().to_string();
            assert!(e.contains("se exige 0600"), "{modo:o}: {e}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn archivo_enlace_carpeta_grande_o_ausente() {
        let real = archivo("real", "frase", 0o600);
        let enlace = real.with_file_name("enlace");
        let _ = std::fs::remove_file(&enlace);
        std::os::unix::fs::symlink(&real, &enlace).unwrap();
        let e = leer_archivo_privado(&enlace).unwrap_err().to_string();
        assert!(e.contains("enlace simbólico"), "{e}");
        let e = leer_archivo_privado(real.parent().unwrap())
            .unwrap_err()
            .to_string();
        assert!(e.contains("no es un archivo"), "{e}");
        let grande = archivo("grande", &"x".repeat(5000), 0o600);
        let e = leer_archivo_privado(&grande).unwrap_err().to_string();
        assert!(e.contains("demasiado grande"), "{e}");
        let e = leer_archivo_privado(&real.with_file_name("no-existe"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("no se pudo leer"), "{e}");
    }

    #[cfg(not(unix))]
    #[test]
    fn archivo_no_disponible_fuera_de_unix() {
        let e = leer_archivo_privado(Path::new("frase.txt"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("solo está disponible en Unix"), "{e}");
    }

    /// La frase se recorta; la contraseña solo pierde el salto de línea final.
    #[cfg(unix)]
    #[test]
    fn recortes_de_frase_y_contrasena() {
        let p = archivo("f", "  una frase \n", 0o600);
        let f = frase_de(&FuenteFrase::Archivo(p), None, &mut |_| {}).unwrap();
        assert_eq!(f.as_str(), "una frase");
        let p = archivo("c", " clave con espacio \r\n", 0o600);
        let c = contrasena(&FuenteContrasena::Archivo(p)).unwrap();
        assert_eq!(c.as_str(), " clave con espacio ");
    }

    #[cfg(unix)]
    #[test]
    fn archivo_nuevo_0600_y_no_pisa() {
        use std::os::unix::fs::PermissionsExt;
        let p = archivo("nuevo", "", 0o600);
        std::fs::remove_file(&p).unwrap();
        escribir_archivo_privado_nuevo(&p, "secreto\n").unwrap();
        let modo = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(modo, 0o600);
        assert_eq!(leer_archivo_privado(&p).unwrap().as_str(), "secreto\n");
        let e = escribir_archivo_privado_nuevo(&p, "otro")
            .unwrap_err()
            .to_string();
        assert!(e.contains("no se pudo crear"), "{e}");
        assert_eq!(leer_archivo_privado(&p).unwrap().as_str(), "secreto\n");
    }

    #[test]
    fn frase_vacia() {
        let e = frase_de(&FuenteFrase::EntornoDePruebas, z("  "), &mut |_| {}).unwrap_err();
        assert!(e.to_string().contains("vacía"), "{e}");
    }
}
