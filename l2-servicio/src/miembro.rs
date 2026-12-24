//! Un miembro de la federación, en su propio proceso (`quantic-l2-miembro`), **solo regtest**.
//!
//! Tiene **una sola llave** (de PRUEBA) y su propia conexión RPC a un nodo. El coordinador
//! (`quantic-l2-servicio` con `[[l2.miembros]]`) no tiene llaves: le pide la firma de cada lote.
//! Antes de firmar, el miembro rehace el lote **por su cuenta** con el puente de
//! `quantic-l2-federada`, sobre su propio estado y su propia vista de la cadena: aplica cada
//! transacción (firma, nonce y saldo), comprueba los depósitos que se barren y los que se
//! acreditan, los retiros y la solvencia, y arma la transacción de lote. Firma solo si esa
//! transacción es **byte a byte** la que le mandaron. Nunca firma dos lotes distintos con el mismo
//! número: anota cada firma en `firmados.reg` (sincronizado) antes de darla, también para
//! después de reiniciarse.
//!
//! Avanza su estado solo con una publicación que su nodo ya conoce (en la mempool o en un
//! bloque, es decir, con `k` firmas válidas) y que vuelve a verificar (`Puente::reaplicar`).
//! Guarda y sirve todos los lotes (`GET /lote/<n>`, D7).
//!
//! Las peticiones `POST` van autenticadas con la clave que comparte con el coordinador
//! ([`crate::autenticacion`]); tienen topes de tamaño, de tiempo y de peticiones a la vez, y el
//! miembro solo escucha en loopback.

use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::{Seek, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, ensure};
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as Ruta, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use quantic_cli::{cartera::Cartera, rpc::Rpc};
use quantic_consensus::{ChainParams, Network};
use quantic_crypto::{hash::sha3_384, hybrid};
use quantic_l2_federada::{
    codigo,
    puente::{Deposito, Parametros, Puente},
};
use quantic_primitives::{Decodable, Encodable, Hash48, Transaction};
use quantic_script::leaf::policy_key_hash;
use quantic_web::{Servidor, ServidorToml, cabeceras};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use crate::{
    CSP, PorRpc, autenticacion as aut, c_dep, disco::Disco, h48, leer_firmantes, leer_llaves,
    outpoint, texto,
};

/// Tope del cuerpo de una petición: 1000 transacciones de unos 7,5 KB en hexadecimal.
pub const MAX_CUERPO_MIEMBRO: usize = 24 * 1024 * 1024;
/// Peticiones atendidas a la vez; las demás reciben 503.
const A_LA_VEZ: usize = 4;
/// Tiempo máximo de una petición.
const TIEMPO_MAX: Duration = Duration::from_secs(60);
/// La tasa que se acepta, como mucho, es este múltiplo de la mínima del nodo propio.
pub const TASA_MAXIMA_FACTOR: u64 = 2;
/// Registro de las firmas dadas.
const FIRMADOS: &str = "firmados.reg";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toml {
    servidor: ServidorToml,
    miembro: MiembroToml,
}

/// Sección `[miembro]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MiembroToml {
    datos: PathBuf,
    /// Archivo privado con **una** semilla de 32 bytes en hexadecimal.
    llave_archivo: PathBuf,
    /// Archivo privado con la clave que comparte con el coordinador.
    clave_coordinador_archivo: PathBuf,
    federacion_llaves: PathBuf,
    consejo_llaves: PathBuf,
    k: u8,
    k_consejo: u8,
    t_r: u32,
    t_d: u32,
    #[serde(default = "c_dep")]
    c_dep: u32,
    cuenta_tarifas: String,
    puente_inicial: String,
}

/// Configuración comprobada de un miembro.
pub struct ConfigMiembro {
    /// La sección `[servidor]`.
    pub servidor: Servidor,
    m: MiembroToml,
}

impl ConfigMiembro {
    /// Lee y comprueba el archivo.
    pub fn leer(ruta: &Path) -> anyhow::Result<Self> {
        let t = std::fs::read_to_string(ruta).with_context(|| format!("{}", ruta.display()))?;
        Self::de_texto(&t)
    }

    /// Solo regtest y solo loopback.
    pub fn de_texto(t: &str) -> anyhow::Result<Self> {
        let t: Toml = toml::from_str(t)?;
        let servidor = t.servidor.comprobar("el miembro de la L2", 600)?;
        ensure!(
            servidor.params.network == Network::Regtest,
            "el miembro de la L2 solo funciona en regtest: no arranca en {}",
            servidor.params.network.name()
        );
        ensure!(
            servidor.escuchar.ip().is_loopback(),
            "el miembro de la L2 solo escucha en loopback (127.0.0.1 o ::1), no en {}",
            servidor.escuchar
        );
        ensure!(
            outpoint(&t.miembro.puente_inicial).is_some(),
            "puente_inicial: tiene que ser txid:vout"
        );
        ensure!(
            h48(&t.miembro.cuenta_tarifas).is_some(),
            "cuenta_tarifas: 96 caracteres hexadecimales"
        );
        Ok(Self {
            servidor,
            m: t.miembro,
        })
    }
}

/// Lo que se pide firmar: lo necesario para que el miembro rehaga el lote, y la transacción
/// (sin testigos) que tendría que salirle.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct PideFirma {
    /// Número del lote.
    pub lote: u64,
    /// Quanta por vbyte de la transacción de lote.
    pub tasa: u64,
    /// Las transacciones del lote, en orden (créditos de depósitos incluidos), en hexadecimal.
    pub txs: Vec<String>,
    /// Los depósitos que barre.
    pub barrer: Vec<DepositoJson>,
    /// La transacción de lote sin testigos, en hexadecimal.
    pub tx: String,
}

/// Un depósito en JSON.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct DepositoJson {
    /// `txid:vout`.
    pub origen: String,
    /// Quanta.
    pub valor: u64,
    /// Cuenta de la L2, en hexadecimal.
    pub cuenta: String,
}

impl DepositoJson {
    /// Desde un depósito.
    pub fn de(d: &Deposito) -> Self {
        Self {
            origen: texto(&d.origen),
            valor: d.valor,
            cuenta: hex::encode(d.cuenta.0),
        }
    }

    fn deposito(&self) -> Option<Deposito> {
        Some(Deposito {
            origen: outpoint(&self.origen)?,
            valor: self.valor,
            cuenta: h48(&self.cuenta)?,
        })
    }
}

/// La firma que devuelve un miembro.
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Firma {
    /// Índice de su llave en la federación.
    pub indice: usize,
    /// Una firma parcial por entrada, en hexadecimal.
    pub partes: Vec<String>,
}

/// Las firmas dadas: número de lote → hash de la transacción firmada (sin testigos).
///
/// Es lo que impide firmar dos lotes distintos con el mismo número, también tras reiniciar. Por
/// eso cualquier duda sobre el registro detiene al miembro en lugar de tomarse como «no firmé
/// nada».
struct Firmados {
    ruta: PathBuf,
    mapa: BTreeMap<u64, Hash48>,
    /// Marca de integridad de la última línea (ceros si no hay ninguna con marca).
    cadena: [u8; MARCA_BYTES],
    /// Una anotación falló y no se pudo deshacer: no se firma nada más hasta reiniciar.
    roto: bool,
}

/// Bytes de la marca de integridad de cada línea de `firmados.reg`.
const MARCA_BYTES: usize = 16;

/// Suma de comprobación de la línea `n hash`: cubre el número, el hash y la suma de la línea
/// anterior. Cambiar un byte de cualquier línea, o quitar una que no sea la última, se nota al
/// abrir. Las líneas de antes, sin suma, no se aceptan (ver [`migrar_firmados`]).
fn marca(anterior: &[u8; MARCA_BYTES], n: u64, h: &Hash48) -> [u8; MARCA_BYTES] {
    let mut b = Vec::with_capacity(32 + MARCA_BYTES + 8 + 48);
    b.extend_from_slice(b"QTC-L2-FIRMADOS-MARCA-v1");
    b.extend_from_slice(anterior);
    b.extend_from_slice(&n.to_le_bytes());
    b.extend_from_slice(&h.0);
    let d = sha3_384(&b);
    let mut m = [0; MARCA_BYTES];
    m.copy_from_slice(&d.0[..MARCA_BYTES]);
    m
}

/// La línea con marca de `n hash`.
fn linea_con_marca(anterior: &[u8; MARCA_BYTES], n: u64, h: &Hash48) -> String {
    format!(
        "{n} {} {}\n",
        hex::encode(h.0),
        hex::encode(marca(anterior, n, h))
    )
}

/// Marca de un número que pudo firmarse antes de rehacer el registro: nunca coincide con el
/// hash de una transacción, así que ese número no se firma.
const DUDOSO: Hash48 = Hash48([0; 48]);

/// Por qué no se firma.
#[derive(Debug)]
enum NoFirmo {
    /// Ya hay otra firma, o una duda, para ese número.
    Otro(String),
    /// No se pudo anotar: no se firma.
    Disco(anyhow::Error),
}

impl Firmados {
    /// Lee el registro: cada línea es `n hash suma` (ver [`marca`]). Una línea completa cuya suma
    /// no cuadra impide arrancar, también si es la última. Una última línea sin terminar solo se
    /// corta si puede ser una escritura cortada (el comienzo de una línea bien formada): esa firma
    /// no se llegó a dar, porque se anota y se sincroniza antes. Si es una línea entera y buena
    /// sin el salto, se da por anotada. Las líneas del formato anterior, sin suma, impiden
    /// arrancar (ver [`migrar_firmados`]). Cualquier otra cosa mal formada, o cualquier error al
    /// leer, impide arrancar.
    ///
    /// Que no exista solo vale en una carpeta nueva (`nueva`): entonces se crea vacío y
    /// sincronizado. En una carpeta ya usada, falta porque se perdió, y el miembro pudo haber
    /// firmado el lote `siguiente` sin verlo publicado: no arranca, salvo con `rehacer`
    /// (`quantic-l2-miembro --rehacer-firmados`), que lo crea con ese número marcado como
    /// dudoso para no firmarlo nunca.
    fn abrir(dir: &Path, nueva: bool, siguiente: u64, rehacer: bool) -> anyhow::Result<Self> {
        let ruta = dir.join(FIRMADOS);
        let b = match std::fs::read(&ruta) {
            Ok(b) => {
                ensure!(
                    !rehacer,
                    "--rehacer-firmados es solo para cuando falta {FIRMADOS}, y {} existe",
                    ruta.display()
                );
                b
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut mapa = BTreeMap::new();
                let mut cadena = [0; MARCA_BYTES];
                let texto = if nueva {
                    String::new()
                } else if rehacer {
                    eprintln!(
                        "AVISO: {FIRMADOS} se rehace: el lote {siguiente} queda como dudoso y \
                         este miembro no lo firmará"
                    );
                    mapa.insert(siguiente, DUDOSO);
                    let l = linea_con_marca(&cadena, siguiente, &DUDOSO);
                    cadena = marca(&cadena, siguiente, &DUDOSO);
                    l
                } else {
                    anyhow::bail!(
                        "falta {} en una carpeta que ya se usó: este miembro pudo haber firmado \
                         el lote {siguiente} y no sabría que no debe firmar otro con ese número. \
                         No se arranca. Si el registro se perdió, arranca una vez con \
                         --rehacer-firmados: no firmará nunca el lote {siguiente} \
                         (docs/l2/servicio.md, «Miembros separados»)",
                        ruta.display()
                    );
                };
                crear_sincronizado(&ruta, texto.as_bytes())?;
                return Ok(Self {
                    ruta,
                    mapa,
                    cadena,
                    roto: false,
                });
            }
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("no se pudo leer {}: no se arranca", ruta.display()));
            }
        };
        let t = String::from_utf8(b)
            .map_err(|_| anyhow::anyhow!("{FIRMADOS} no es texto válido: no se arranca"))?;
        let mut mapa = BTreeMap::new();
        let lineas: Vec<&str> = t.split('\n').collect();
        let hasta = lineas.len() - 1; // la última es la parte tras el último '\n'
        let mut cadena = [0; MARCA_BYTES];
        for (i, l) in lineas[..hasta].iter().enumerate() {
            let (n, h, m) = leer_linea(l, &cadena, i + 1)?;
            cadena = m;
            ensure!(
                mapa.insert(n, h).is_none(),
                "{FIRMADOS}: el lote {n} aparece dos veces"
            );
        }
        let cola = lineas[hasta];
        if !cola.is_empty() {
            if let Ok((n, h, m)) = leer_linea(cola, &cadena, hasta + 1) {
                // Una línea entera y buena a la que le falta el salto: se da por anotada (no se
                // firma otra cosa con ese número) y se le pone el salto.
                ensure!(
                    mapa.insert(n, h).is_none(),
                    "{FIRMADOS}: el lote {n} aparece dos veces"
                );
                cadena = m;
                let mut f = OpenOptions::new().write(true).open(&ruta)?;
                f.seek(std::io::SeekFrom::End(0))?;
                f.write_all(b"\n")?;
                f.sync_all()?;
            } else {
                // Solo se descarta lo que puede ser una escritura cortada: el comienzo de una
                // línea bien formada. Cualquier otra cosa (un salto cambiado, bytes de más) es un
                // daño y no se arranca: si no, se perdería la firma de la última línea.
                ensure!(
                    comienzo_de_linea(cola),
                    "{FIRMADOS}: la última línea no está terminada y no es una escritura cortada: \
                     el registro está dañado. No se arranca (docs/l2/servicio.md, «Miembros \
                     separados»)"
                );
                let sano = t.len() - cola.len();
                let f = OpenOptions::new().write(true).open(&ruta)?;
                f.set_len(sano as u64)?;
                f.sync_all()?;
            }
        }
        Ok(Self {
            ruta,
            mapa,
            cadena,
            roto: false,
        })
    }

    /// Decide si se puede firmar el lote `n` con la transacción `h` y, si es la primera vez,
    /// lo anota y lo sincroniza **antes** de firmar.
    fn reservar(&mut self, n: u64, h: Hash48) -> Result<(), NoFirmo> {
        self.reservar_con(n, h, |f, b| {
            f.write_all(b)?;
            f.sync_data()
        })
    }

    fn reservar_con(
        &mut self,
        n: u64,
        h: Hash48,
        escribir: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), NoFirmo> {
        if self.roto {
            return Err(NoFirmo::Disco(anyhow::anyhow!(
                "{FIRMADOS} quedó con una escritura a medias que no se pudo deshacer: no se \
                 firma nada más hasta reiniciar"
            )));
        }
        match self.mapa.get(&n) {
            Some(otra) if *otra == DUDOSO => {
                return Err(NoFirmo::Otro(format!(
                    "no sé si ya firmé un lote {n} ({FIRMADOS} se rehízo): no firmo ese número"
                )));
            }
            Some(otra) if *otra != h => {
                return Err(NoFirmo::Otro(format!(
                    "ya firmé otro lote con el número {n}: no firmo dos"
                )));
            }
            Some(_) => return Ok(()),
            None => {}
        }
        let r = (|| {
            // Sin `create`: si el registro desapareció, no se firma. Sin `append`: en Windows
            // quita el permiso de escritura que necesita `set_len` para deshacer, así que se
            // abre para escribir y se escribe al final (un solo proceso usa la carpeta, #136).
            let mut f = OpenOptions::new().write(true).open(&self.ruta)?;
            let largo = f.seek(std::io::SeekFrom::End(0))?;
            let linea = linea_con_marca(&self.cadena, n, &h);
            if let Err(e) = escribir(&mut f, linea.as_bytes()) {
                // Pudo quedar una línea a medias: se corta donde estaba. Si ni eso se puede, no
                // se firma nada más hasta reiniciar (al abrir, una línea sin terminar se corta).
                let deshecho = f.set_len(largo).and_then(|()| f.sync_data()).is_ok();
                self.roto = !deshecho;
                return Err(e);
            }
            Ok(())
        })();
        r.with_context(|| format!("no se pudo anotar la firma en {}", self.ruta.display()))
            .map_err(NoFirmo::Disco)?;
        self.mapa.insert(n, h);
        self.cadena = marca(&self.cadena, n, &h);
        Ok(())
    }
}

/// Largo en hexadecimal de la suma de una línea de `firmados.reg`.
const SUMA_HEX: usize = 2 * MARCA_BYTES;

/// Lee la línea `numero`-ésima de `firmados.reg`, `n hash suma`, con `anterior` la suma de la
/// línea de antes. Exige la forma canónica y que la suma cuadre.
fn leer_linea(
    l: &str,
    anterior: &[u8; MARCA_BYTES],
    numero: usize,
) -> anyhow::Result<(u64, Hash48, [u8; MARCA_BYTES])> {
    let c: Vec<&str> = l.split(' ').collect();
    if c.len() == 2 && c[0].parse::<u64>().is_ok() && h48(c[1]).is_some() {
        anyhow::bail!(
            "{FIRMADOS}: la línea {numero} es del formato anterior, sin suma de comprobación. No se \
             arranca: un dígito cambiado en esas líneas no se nota. Revísalas y conviértelas una \
             vez con quantic-l2-miembro --migrar-firmados (docs/l2/servicio.md, «Miembros \
             separados»)"
        );
    }
    let mala = || format!("{FIRMADOS}: línea {numero} mal formada: no se arranca");
    ensure!(c.len() == 3, "{}", mala());
    let n = c[0].parse::<u64>().ok().with_context(mala)?;
    let h = h48(c[1]).with_context(mala)?;
    ensure!(
        n.to_string() == c[0] && hex::encode(h.0) == c[1],
        "{}",
        mala()
    );
    let m = marca(anterior, n, &h);
    ensure!(
        c[2] == hex::encode(m),
        "{FIRMADOS}: la suma de la línea {numero} no cuadra: el registro está dañado y este \
         miembro podría firmar dos lotes con el mismo número. No se arranca. Si no se puede \
         recuperar, apártalo y arranca una vez con --rehacer-firmados (docs/l2/servicio.md, \
         «Miembros separados»)"
    );
    Ok((n, h, m))
}

/// Si `t` puede ser el comienzo de una línea `n hash suma` cortada al escribirla: dígitos, y
/// quizás un espacio, hexadecimal, otro espacio y menos hexadecimal que una suma entera.
fn comienzo_de_linea(t: &str) -> bool {
    let es_hex = |s: &str| s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let c: Vec<&str> = t.split(' ').collect();
    let digitos = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    match c.as_slice() {
        [n] => digitos(n),
        [n, h] => !n.is_empty() && digitos(n) && h.len() <= 96 && es_hex(h),
        [n, h, s] => {
            !n.is_empty()
                && digitos(n)
                && h.len() == 96
                && es_hex(h)
                && s.len() < SUMA_HEX
                && es_hex(s)
        }
        _ => false,
    }
}

/// Convierte un `firmados.reg` del formato anterior (`n hash`, sin suma) al de ahora, una vez y a
/// pedido del operador (`quantic-l2-miembro --migrar-firmados`). Guarda el original en
/// `firmados.reg.sin-suma`. No arregla nada: si el archivo no es entero del formato anterior,
/// bien formado y sin números repetidos, no lo toca. Lo que diga ese archivo se da por bueno, así
/// que el operador tiene que revisarlo antes (cada número tiene que ser el de un lote que firmó).
fn migrar_firmados(dir: &Path) -> anyhow::Result<usize> {
    let ruta = dir.join(FIRMADOS);
    let copia = dir.join(format!("{FIRMADOS}.sin-suma"));
    ensure!(
        !copia.exists(),
        "{} ya existe: ¿ya se migró? No se toca nada",
        copia.display()
    );
    let t = std::fs::read_to_string(&ruta)
        .with_context(|| format!("no se pudo leer {}", ruta.display()))?;
    ensure!(
        t.is_empty() || t.ends_with('\n'),
        "{FIRMADOS} no termina en un salto de línea: no se migra"
    );
    let mut vistos = std::collections::BTreeSet::new();
    let mut nuevo = String::new();
    let mut cadena = [0; MARCA_BYTES];
    for (i, l) in t.lines().enumerate() {
        let mala = || {
            format!(
                "{FIRMADOS}: la línea {} no es del formato anterior: no se migra",
                i + 1
            )
        };
        let (n, h) = l.split_once(' ').with_context(mala)?;
        let n = n
            .parse::<u64>()
            .ok()
            .filter(|v| v.to_string() == n)
            .with_context(mala)?;
        let h = h48(h)
            .filter(|x| hex::encode(x.0) == h)
            .with_context(mala)?;
        ensure!(
            vistos.insert(n),
            "{FIRMADOS}: el lote {n} aparece dos veces: no se migra"
        );
        nuevo.push_str(&linea_con_marca(&cadena, n, &h));
        cadena = marca(&cadena, n, &h);
    }
    std::fs::copy(&ruta, &copia)
        .with_context(|| format!("no se pudo copiar a {}", copia.display()))?;
    let tmp = dir.join(format!("{FIRMADOS}.nuevo"));
    let _ = std::fs::remove_file(&tmp);
    crear_sincronizado(&tmp, nuevo.as_bytes())?;
    std::fs::rename(&tmp, &ruta)
        .with_context(|| format!("no se pudo reemplazar {}", ruta.display()))?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(vistos.len())
}

/// Crea `ruta` con `b`, sincronizada, y sincroniza la carpeta. Falla si ya existe.
fn crear_sincronizado(ruta: &Path, b: &[u8]) -> anyhow::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(ruta)
        .with_context(|| format!("no se pudo crear {}", ruta.display()))?;
    f.write_all(b)?;
    f.sync_all()?;
    #[cfg(unix)]
    if let Some(d) = ruta.parent() {
        std::fs::File::open(d)?.sync_all()?;
    }
    Ok(())
}

/// Una carpeta de datos que nunca se usó: no existe o está vacía.
fn carpeta_nueva(d: &Path) -> anyhow::Result<bool> {
    match std::fs::read_dir(d) {
        Ok(mut it) => Ok(it.next().is_none()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e).with_context(|| format!("no se pudo leer {}", d.display())),
    }
}

struct Interno {
    puente: Puente,
    firmados: Firmados,
}

/// Un miembro en marcha.
pub struct Miembro {
    rpc: Rpc,
    disco: Disco,
    llave: hybrid::SecretKey,
    indice: usize,
    clave: Vec<u8>,
    interno: Mutex<Interno>,
    turnos: Semaphore,
}

/// Error de una petición: código y mensaje.
struct Falla(StatusCode, String);

fn mala(m: impl Into<String>) -> Falla {
    Falla(StatusCode::BAD_REQUEST, m.into())
}

fn conflicto(v: Value) -> Falla {
    Falla(StatusCode::CONFLICT, v.to_string())
}

impl Miembro {
    fn siguiente(i: &Interno) -> u64 {
        i.puente.ultimo().map_or(0, |e| e.numero + 1)
    }

    /// Rehace el lote pedido y, si coincide y no contradice una firma anterior, lo firma.
    async fn firmar(&self, p: PideFirma) -> Result<Value, Falla> {
        let minima = Cartera::tasa_minima(&self.rpc)
            .await
            .map_err(|e| Falla(StatusCode::BAD_GATEWAY, format!("nodo: {e:#}")))?;
        if p.tasa < minima || p.tasa > minima.saturating_mul(TASA_MAXIMA_FACTOR) {
            return Err(mala(format!(
                "tasa {} fuera de lo aceptado ({minima} a {} según mi nodo)",
                p.tasa,
                minima.saturating_mul(TASA_MAXIMA_FACTOR)
            )));
        }
        let txs = p
            .txs
            .iter()
            .map(|t| {
                hex::decode(t)
                    .ok()
                    .and_then(|b| codigo::firmada_de_bytes(&b).ok())
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| mala("una transacción de la L2 está mal formada"))?;
        let barrer = p
            .barrer
            .iter()
            .map(DepositoJson::deposito)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| mala("un depósito está mal formado"))?;
        let pedida = hex::decode(&p.tx)
            .ok()
            .and_then(|b| Transaction::from_bytes(&b).ok())
            .ok_or_else(|| mala("la transacción de lote está mal formada"))?;
        let mut i = self.interno.lock().await;
        let sig = Self::siguiente(&i);
        if p.lote > sig {
            return Err(conflicto(json!({ "falta_desde": sig })));
        }
        if p.lote < sig {
            return Err(conflicto(
                json!({ "error": format!("el lote {} ya se publicó", p.lote) }),
            ));
        }
        let h = PorRpc(&self.rpc);
        let prop = i
            .puente
            .proponer(txs, &barrer, &h, p.tasa)
            .map_err(|e| mala(format!("el lote no vale para mí: {e}")))?;
        if prop.lote.encabezado.numero != p.lote {
            return Err(mala("el número del lote no es el que sigue"));
        }
        let mia = prop.gasto.tx.to_bytes();
        if mia != pedida.to_bytes() {
            return Err(mala(
                "la transacción de lote no es la que resulta del lote: no la firmo",
            ));
        }
        let hash = sha3_384(&mia);
        i.firmados.reservar(p.lote, hash).map_err(|e| match e {
            NoFirmo::Otro(m) => conflicto(json!({ "error": m })),
            NoFirmo::Disco(e) => Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
        })?;
        let (indice, partes) = prop
            .gasto
            .firmar(&self.llave)
            .map_err(|e| Falla(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        debug_assert_eq!(indice, self.indice);
        eprintln!("lote {} firmado", p.lote);
        Ok(json!(Firma {
            indice,
            partes: partes.iter().map(hex::encode).collect(),
        }))
    }

    /// Avanza con una publicación que su nodo ya conoce y que vuelve a verificar.
    async fn publicado(&self, cuerpo: &[u8]) -> Result<Value, Falla> {
        let b = hex::decode(String::from_utf8_lossy(cuerpo).trim())
            .map_err(|_| mala("se espera hexadecimal"))?;
        let p = codigo::publicacion_de_bytes(&b).map_err(|_| mala("publicación mal formada"))?;
        let n = p.lote.encabezado.numero;
        let txid = quantic_crypto::ids::txid(&p.tx);
        let conocida = self
            .rpc
            .call(
                "getrawtransaction",
                vec![json!(hex::encode(txid.0)), json!(true)],
            )
            .await
            .is_ok();
        let mut i = self.interno.lock().await;
        let sig = Self::siguiente(&i);
        if n < sig {
            // Ya la tengo: tiene que ser la misma.
            let guardada = self
                .disco
                .lote(n)
                .map_err(|e| Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
            return if guardada.as_deref() == Some(&b[..]) {
                Ok(json!({ "lote": n }))
            } else {
                Err(conflicto(
                    json!({ "error": format!("ya tengo otro lote {n}") }),
                ))
            };
        }
        if n > sig {
            return Err(conflicto(json!({ "falta_desde": sig })));
        }
        if !conocida {
            return Err(conflicto(json!({
                "error": "mi nodo no conoce la transacción de ese lote"
            })));
        }
        let h = PorRpc(&self.rpc);
        let mut nuevo = i.puente.clone();
        nuevo
            .reaplicar(&p, &h)
            .map_err(|e| mala(format!("la publicación no vale para mí: {e}")))?;
        self.disco
            .guardar_lote(n, &p)
            .map_err(|e| Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        i.puente = nuevo;
        eprintln!("lote {n} publicado y verificado");
        Ok(json!({ "lote": n }))
    }
}

type Servido = Arc<Miembro>;

fn respuesta(codigo: StatusCode, cuerpo: Vec<u8>, autenticar: Option<(&[u8], &[u8])>) -> Response {
    let mut r = (codigo, cuerpo.clone()).into_response();
    r.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if let Some((clave, de_pedido)) = autenticar {
        let a = aut::respuesta(clave, de_pedido, codigo.as_u16(), &cuerpo);
        if let Ok(v) = HeaderValue::from_str(&a) {
            r.headers_mut().insert(aut::CABECERA, v);
        }
    }
    r
}

fn cuerpo_de(r: &Result<Value, Falla>) -> (StatusCode, Vec<u8>) {
    match r {
        Ok(v) => (StatusCode::OK, v.to_string().into_bytes()),
        Err(Falla(c, m)) => {
            let v: Value =
                serde_json::from_str(m).unwrap_or_else(|_| json!({ "error": m.clone() }));
            (*c, v.to_string().into_bytes())
        }
    }
}

/// Comprueba la autenticación, toma un turno y limita el tiempo.
async fn autenticado<F, Fut>(
    s: &Miembro,
    metodo: &str,
    ruta: &str,
    h: &HeaderMap,
    cuerpo: &Bytes,
    f: F,
) -> Response
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Value, Falla>>,
{
    let cab = h.get(aut::CABECERA).and_then(|v| v.to_str().ok());
    let mac = match aut::comprobar_pedido(&s.clave, metodo, ruta, cuerpo, cab, quantic_web::ahora())
    {
        Ok(m) => m,
        Err(e) => {
            eprintln!("petición rechazada: {e}");
            return respuesta(
                StatusCode::UNAUTHORIZED,
                json!({ "error": e }).to_string().into_bytes(),
                None,
            );
        }
    };
    let Ok(_turno) = s.turnos.try_acquire() else {
        let (c, b) = (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "ocupado" }).to_string().into_bytes(),
        );
        return respuesta(c, b, Some((&s.clave, &mac)));
    };
    let r = match tokio::time::timeout(TIEMPO_MAX, f()).await {
        Ok(r) => r,
        Err(_) => Err(Falla(StatusCode::GATEWAY_TIMEOUT, "tardó demasiado".into())),
    };
    if let Err(Falla(c, m)) = &r {
        eprintln!("{ruta}: {c} {m}");
    }
    let (c, b) = cuerpo_de(&r);
    respuesta(c, b, Some((&s.clave, &mac)))
}

async fn firmar(State(s): State<Servido>, h: HeaderMap, cuerpo: Bytes) -> Response {
    let s2 = s.clone();
    let c2 = cuerpo.clone();
    autenticado(&s, "POST", "/firmar", &h, &cuerpo, || async move {
        let p: PideFirma = serde_json::from_slice(&c2).map_err(|_| mala("petición mal formada"))?;
        s2.firmar(p).await
    })
    .await
}

async fn publicado(State(s): State<Servido>, h: HeaderMap, cuerpo: Bytes) -> Response {
    let s2 = s.clone();
    let c2 = cuerpo.clone();
    autenticado(&s, "POST", "/publicado", &h, &cuerpo, || async move {
        s2.publicado(&c2).await
    })
    .await
}

async fn lote(State(s): State<Servido>, Ruta(n): Ruta<String>) -> Response {
    let r = match n.parse::<u64>() {
        Err(_) => Err(mala("número de lote inválido")),
        Ok(n) => match s.disco.lote(n) {
            Ok(Some(b)) => Ok(json!({ "numero": n, "hex": hex::encode(b) })),
            Ok(None) => Err(Falla(StatusCode::NOT_FOUND, "no existe".into())),
            Err(e) => Err(Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))),
        },
    };
    let (c, b) = cuerpo_de(&r);
    respuesta(c, b, None)
}

async fn estado(State(s): State<Servido>) -> Response {
    let i = s.interno.lock().await;
    let v = json!({
        "red": "regtest",
        "indice": s.indice,
        "lote": i.puente.ultimo().map(|e| e.numero),
        "raiz_estado": hex::encode(i.puente.estado().raiz().0),
        "firmados": i.firmados.mapa.len(),
    });
    respuesta(StatusCode::OK, v.to_string().into_bytes(), None)
}

/// `quantic-l2-miembro --migrar-firmados`: convierte `firmados.reg` al formato con suma (ver
/// [`migrar_firmados`]) con la carpeta bloqueada, así que no corre con el miembro en marcha.
/// Devuelve cuántas líneas convirtió.
pub fn migrar(cfg: &ConfigMiembro) -> anyhow::Result<usize> {
    let _bloqueo = Disco::abrir(&cfg.m.datos)?;
    migrar_firmados(&cfg.m.datos)
}

/// Lee la configuración, reconstruye su estado desde sus propios lotes y atiende.
///
/// `rehacer_firmados`: ver [`Firmados::abrir`]; solo cuando falta `firmados.reg` en una carpeta
/// ya usada.
pub async fn servir_miembro(cfg: ConfigMiembro, rehacer_firmados: bool) -> anyhow::Result<()> {
    let rpc = cfg.servidor.rpc()?;
    cfg.servidor.comprobar_nodo(&rpc).await?;
    let m = &cfg.m;
    let params = Parametros {
        federacion: leer_llaves(&m.federacion_llaves)?,
        k: m.k,
        consejo: leer_llaves(&m.consejo_llaves)?,
        k_consejo: m.k_consejo,
        t_r: m.t_r,
        t_d: m.t_d,
        c_dep: m.c_dep,
        cuenta_tarifas: h48(&m.cuenta_tarifas).context("cuenta_tarifas")?,
    };
    params.comprobar(&ChainParams::regtest())?;
    let mut llaves = leer_firmantes(&m.llave_archivo)?;
    ensure!(
        llaves.len() == 1,
        "{}: un miembro tiene exactamente una llave, y el archivo trae {}",
        m.llave_archivo.display(),
        llaves.len()
    );
    let llave = llaves.remove(0);
    let kh = policy_key_hash(&llave.public());
    let indice = params
        .federacion
        .iter()
        .position(|pk| policy_key_hash(pk) == kh)
        .context("la llave del miembro no es de la federación")?;
    let clave = aut::leer_clave(&m.clave_coordinador_archivo)?;
    let inicial = outpoint(&m.puente_inicial).context("puente_inicial")?;
    let h = PorRpc(&rpc);
    use quantic_l2_federada::puente::Hechos;
    let salida = h
        .salida(&inicial)
        .context("el nodo no conoce puente_inicial (¿falta txindex = true?)")?;
    ensure!(
        salida.commitment == params.compromiso_puente(),
        "puente_inicial no paga a la salida puente de estos parámetros"
    );
    let mut puente = Puente::nuevo(params, ChainParams::regtest(), (inicial, salida.value.0))?;
    // Antes de abrir el disco, que crea archivos en la carpeta.
    let nueva = carpeta_nueva(&m.datos)?;
    let disco = Disco::abrir(&m.datos)?;
    for p in disco.lotes()? {
        puente.reaplicar(&p, &h).with_context(|| {
            format!(
                "el lote {} guardado no se puede volver a aplicar",
                p.lote.encabezado.numero
            )
        })?;
    }
    let siguiente = puente.ultimo().map_or(0, |e| e.numero + 1);
    let firmados = Firmados::abrir(&m.datos, nueva, siguiente, rehacer_firmados)?;
    eprintln!(
        "miembro {indice}: {} lotes cargados, {} firmas anotadas",
        puente.ultimo().map_or(0, |e| e.numero + 1),
        firmados.mapa.len()
    );
    let miembro = Arc::new(Miembro {
        rpc,
        disco,
        llave,
        indice,
        clave,
        interno: Mutex::new(Interno { puente, firmados }),
        turnos: Semaphore::new(A_LA_VEZ),
    });
    let app = Router::new()
        .route("/estado", get(estado))
        .route("/lote/{n}", get(lote))
        .route("/firmar", post(firmar))
        .route("/publicado", post(publicado))
        .fallback(|| async { (StatusCode::NOT_FOUND, "no existe").into_response() })
        .layer(DefaultBodyLimit::max(MAX_CUERPO_MIEMBRO))
        .with_state(miembro)
        .layer(axum::middleware::map_response(|r| async {
            cabeceras(r, CSP)
        }));
    let escucha = tokio::net::TcpListener::bind(cfg.servidor.escuchar).await?;
    eprintln!(
        "AVISO: regtest y llave de PRUEBA.\nMiembro {indice} de la L2 en http://{}",
        escucha.local_addr()?
    );
    axum::serve(
        escucha,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("l2-miembro-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn firmados_sobrevive_un_reinicio_y_descarta_una_linea_cortada() {
        let d = tmp("firmados");
        let mut f = Firmados::abrir(&d, true, 0, false).unwrap();
        f.reservar(0, Hash48([1; 48])).unwrap();
        f.reservar(1, Hash48([2; 48])).unwrap();
        // Una firma que se estaba anotando cuando se cortó: no se había dado.
        let mut a = OpenOptions::new()
            .append(true)
            .open(d.join(FIRMADOS))
            .unwrap();
        a.write_all(b"2 abcd").unwrap();
        drop(a);
        let mut f = Firmados::abrir(&d, false, 2, false).unwrap();
        assert_eq!(f.mapa.len(), 2);
        assert_eq!(f.mapa[&1], Hash48([2; 48]));
        f.reservar(2, Hash48([3; 48])).unwrap();
        assert_eq!(Firmados::abrir(&d, false, 3, false).unwrap().mapa.len(), 3);
        // Una línea mal formada en medio, o un lote repetido: error.
        std::fs::write(d.join(FIRMADOS), "0 zz\n1 aa\n").unwrap();
        assert!(Firmados::abrir(&d, false, 0, false).is_err());
        let h = hex::encode([1u8; 48]);
        std::fs::write(d.join(FIRMADOS), format!("0 {h}\n0 {h}\n")).unwrap();
        assert!(Firmados::abrir(&d, false, 0, false).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Un registro dañado nunca deja firmar otro lote con un número ya firmado. Cambiar cualquier
    /// byte de un registro válido a cualquier otro valor, también en la última línea y en su
    /// salto, o no deja arrancar o deja todos los números protegidos. Quitar una línea del medio
    /// no deja arrancar. (Que falte la última línea entera no se puede distinguir de una firma que
    /// nunca se dio; por eso se anota y se sincroniza antes de firmar.)
    #[test]
    fn un_registro_danado_nunca_deja_firmar_dos_veces() {
        let d = tmp("danado");
        // Con una línea dudosa, como tras --rehacer-firmados, y tres firmas.
        let mut f = Firmados::abrir(&d, false, 6, true).unwrap();
        let firmas = [
            (7u64, Hash48([1; 48])),
            (8, Hash48([2; 48])),
            (9, Hash48([3; 48])),
        ];
        for (n, h) in firmas {
            f.reservar(n, h).unwrap();
        }
        let numeros = [6u64, 7, 8, 9];
        let bueno = std::fs::read(d.join(FIRMADOS)).unwrap();
        let protegido = |b: &[u8]| -> bool {
            std::fs::write(d.join(FIRMADOS), b).unwrap();
            let Ok(mut f) = Firmados::abrir(&d, false, 9, false) else {
                return true;
            };
            numeros
                .iter()
                .all(|n| f.reservar(*n, Hash48([0xee; 48])).is_err())
        };
        assert!(protegido(&bueno));
        for i in 0..bueno.len() {
            for x in 0..=255u8 {
                if bueno[i] == x {
                    continue;
                }
                let mut b = bueno.clone();
                b[i] = x;
                assert!(
                    protegido(&b),
                    "byte {i} a {x}: {}",
                    String::from_utf8_lossy(&b)
                );
            }
        }
        // Quitar la línea del medio no deja arrancar.
        let lineas: Vec<&[u8]> = bueno.split_inclusive(|b| *b == b'\n').collect();
        let sin_medio = [lineas[0], lineas[1], lineas[3]].concat();
        std::fs::write(d.join(FIRMADOS), &sin_medio).unwrap();
        assert!(Firmados::abrir(&d, false, 9, false).is_err());
        // Una escritura cortada de la línea siguiente se descarta, y lo anterior sigue protegido.
        let mut cortada = bueno.clone();
        cortada.extend_from_slice(b"10 abc");
        assert!(protegido(&cortada));
        std::fs::write(d.join(FIRMADOS), &cortada).unwrap();
        let mut f = Firmados::abrir(&d, false, 10, false).unwrap();
        assert_eq!(std::fs::read(d.join(FIRMADOS)).unwrap(), bueno);
        f.reservar(10, Hash48([4; 48])).unwrap();
        // La última línea entera sin su salto se da por anotada.
        let con_diez = std::fs::read(d.join(FIRMADOS)).unwrap();
        std::fs::write(d.join(FIRMADOS), &con_diez[..con_diez.len() - 1]).unwrap();
        let mut f = Firmados::abrir(&d, false, 11, false).unwrap();
        assert!(f.reservar(10, Hash48([5; 48])).is_err());
        assert_eq!(std::fs::read(d.join(FIRMADOS)).unwrap(), con_diez);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Las líneas del formato anterior, sin suma, no se aceptan: el miembro no arranca hasta que
    /// el operador las convierte con `--migrar-firmados`, que guarda el original.
    #[test]
    fn el_formato_anterior_no_arranca_hasta_migrarlo() {
        let d = tmp("anterior");
        std::fs::create_dir_all(&d).unwrap();
        let h = hex::encode([5u8; 48]);
        let viejo = format!("3 {h}\n4 {}\n", hex::encode([6u8; 48]));
        std::fs::write(d.join(FIRMADOS), &viejo).unwrap();
        let e = Firmados::abrir(&d, false, 5, false)
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("--migrar-firmados"), "{e}");
        // Mezclado con líneas con suma, tampoco.
        let mut f = Firmados::abrir(&tmp("anterior-b"), true, 0, false).unwrap();
        f.reservar(0, Hash48([1; 48])).unwrap();
        let mut t = std::fs::read_to_string(f.ruta.clone()).unwrap();
        t.push_str(&format!("1 {h}\n"));
        std::fs::write(&f.ruta, &t).unwrap();
        assert!(Firmados::abrir(f.ruta.parent().unwrap(), false, 2, false).is_err());
        // La migración no toca un archivo que no sea entero del formato anterior.
        assert!(migrar_firmados(f.ruta.parent().unwrap()).is_err());
        assert_eq!(std::fs::read_to_string(&f.ruta).unwrap(), t);
        // Ni uno con un número repetido, ni uno sin el salto final, ni uno no canónico.
        for malo in [
            format!("3 {h}\n3 {h}\n"),
            format!("3 {h}"),
            format!("03 {h}\n"),
        ] {
            let e = tmp("anterior-c");
            std::fs::create_dir_all(&e).unwrap();
            std::fs::write(e.join(FIRMADOS), &malo).unwrap();
            assert!(migrar_firmados(&e).is_err(), "{malo:?}");
            assert_eq!(std::fs::read_to_string(e.join(FIRMADOS)).unwrap(), malo);
            assert!(!e.join(format!("{FIRMADOS}.sin-suma")).exists());
            let _ = std::fs::remove_dir_all(&e);
        }
        // Y convierte uno que sí, guardando el original.
        assert_eq!(migrar_firmados(&d).unwrap(), 2);
        assert_eq!(
            std::fs::read_to_string(d.join(format!("{FIRMADOS}.sin-suma"))).unwrap(),
            viejo
        );
        let mut f = Firmados::abrir(&d, false, 5, false).unwrap();
        assert!(f.reservar(3, Hash48([7; 48])).is_err());
        assert!(f.reservar(4, Hash48([7; 48])).is_err());
        f.reservar(5, Hash48([7; 48])).unwrap();
        // Una segunda migración no se hace.
        assert!(migrar_firmados(&d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// No firma el lote `n` con otra transacción.
    fn no_firma_otro(f: &mut Firmados, n: u64) {
        assert!(
            f.reservar(n, Hash48([0xee; 48])).is_err(),
            "firmaría otro lote {n}"
        );
    }

    fn texto_de(e: anyhow::Error) -> String {
        format!("{e:#}")
    }

    #[test]
    fn un_registro_que_no_se_puede_leer_no_cuenta_como_vacio() {
        let d = tmp("ilegible");
        let mut f = Firmados::abrir(&d, true, 0, false).unwrap();
        f.reservar(0, Hash48([1; 48])).unwrap();
        drop(f);
        let ruta = d.join(FIRMADOS);
        let bueno = std::fs::read(&ruta).unwrap();
        // Bytes que no son texto: no arranca.
        let mut malo = bueno.clone();
        malo.extend_from_slice(b"1 \xff\xfe\n");
        std::fs::write(&ruta, &malo).unwrap();
        let e = texto_de(Firmados::abrir(&d, false, 1, false).err().unwrap());
        assert!(e.contains("no es texto"), "{e}");
        std::fs::write(&ruta, &bueno).unwrap();
        // Sin permiso de lectura: no arranca (salvo como root, que lee igual).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ruta, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read(&ruta).is_err() {
                let e = texto_de(Firmados::abrir(&d, false, 1, false).err().unwrap());
                assert!(e.contains("no se pudo leer"), "{e}");
            }
            std::fs::set_permissions(&ruta, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        // Una carpeta en lugar del archivo: tampoco.
        std::fs::remove_file(&ruta).unwrap();
        std::fs::create_dir(&ruta).unwrap();
        assert!(Firmados::abrir(&d, false, 1, false).is_err());
        std::fs::remove_dir(&ruta).unwrap();
        std::fs::write(&ruta, &bueno).unwrap();
        let mut f = Firmados::abrir(&d, false, 1, false).unwrap();
        no_firma_otro(&mut f, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sin_registro_en_una_carpeta_usada_no_arranca_sin_rehacerlo() {
        let d = tmp("borrado");
        let mut f = Firmados::abrir(&d, true, 0, false).unwrap();
        assert!(d.join(FIRMADOS).exists(), "se crea al empezar");
        f.reservar(0, Hash48([1; 48])).unwrap();
        // Se borra con el miembro en marcha: no se firma (ni se vuelve a crear vacío).
        std::fs::remove_file(d.join(FIRMADOS)).unwrap();
        assert!(matches!(
            f.reservar(1, Hash48([2; 48])),
            Err(NoFirmo::Disco(_))
        ));
        assert!(!d.join(FIRMADOS).exists());
        no_firma_otro(&mut f, 0);
        drop(f);
        // Al arrancar, con lotes guardados (aquí, el 0 publicado): no arranca.
        let e = texto_de(Firmados::abrir(&d, false, 1, false).err().unwrap());
        assert!(
            e.contains("--rehacer-firmados") && e.contains("lote 1"),
            "{e}"
        );
        assert!(!d.join(FIRMADOS).exists());
        // Rehecho: el lote 1, que pudo firmar, no lo firma nunca; el 2, sí.
        let mut f = Firmados::abrir(&d, false, 1, true).unwrap();
        let e = f.reservar(1, Hash48([2; 48])).err().unwrap();
        assert!(
            matches!(&e, NoFirmo::Otro(m) if m.contains("no sé si ya firmé")),
            "{e:?}"
        );
        f.reservar(2, Hash48([3; 48])).unwrap();
        drop(f);
        let mut f = Firmados::abrir(&d, false, 2, false).unwrap();
        no_firma_otro(&mut f, 1);
        no_firma_otro(&mut f, 2);
        drop(f);
        // Rehacer cuando el registro existe: no.
        assert!(Firmados::abrir(&d, false, 3, true).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn una_anotacion_que_falla_se_deshace_o_detiene_las_firmas() {
        let d = tmp("escritura");
        let mut f = Firmados::abrir(&d, true, 0, false).unwrap();
        f.reservar(0, Hash48([1; 48])).unwrap();
        let antes = std::fs::read(d.join(FIRMADOS)).unwrap();
        // Escribe media línea y falla: se deshace y no se firma.
        let r = f.reservar_con(1, Hash48([2; 48]), |a, b| {
            a.write_all(&b[..b.len() / 2])?;
            Err(std::io::Error::other("disco lleno"))
        });
        assert!(matches!(r, Err(NoFirmo::Disco(_))));
        assert_eq!(std::fs::read(d.join(FIRMADOS)).unwrap(), antes);
        assert!(!f.roto && !f.mapa.contains_key(&1));
        no_firma_otro(&mut f, 0);
        // La firma no se dio, así que se puede volver a intentar, y queda bien anotada.
        f.reservar(1, Hash48([2; 48])).unwrap();
        drop(f);
        let mut f = Firmados::abrir(&d, false, 2, false).unwrap();
        assert_eq!(f.mapa.len(), 2);
        no_firma_otro(&mut f, 0);
        no_firma_otro(&mut f, 1);
        // Una escritura que falla y no se puede deshacer (/dev/full no se corta): no se firma
        // nada más, ni siquiera lo ya anotado.
        #[cfg(target_os = "linux")]
        {
            let ruta = d.join(FIRMADOS);
            std::fs::remove_file(&ruta).unwrap();
            std::os::unix::fs::symlink("/dev/full", &ruta).unwrap();
            assert!(matches!(
                f.reservar(2, Hash48([3; 48])),
                Err(NoFirmo::Disco(_))
            ));
            assert!(f.roto);
            for (n, h) in [(0, [1; 48]), (2, [3; 48]), (3, [4; 48])] {
                let e = f.reservar(n, Hash48(h)).err().unwrap();
                assert!(
                    matches!(&e, NoFirmo::Disco(m) if format!("{m}").contains("hasta reiniciar")),
                    "{e:?}"
                );
            }
            no_firma_otro(&mut f, 1);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn el_ejemplo_es_valido_con_sus_pendientes() {
        let ej = include_str!("../miembro.regtest.toml.example");
        let t = ej
            .replace(
                "cuenta_tarifas = \"PENDIENTE(usuario)\"",
                &format!("cuenta_tarifas = \"{}\"", "ab".repeat(48)),
            )
            .replace(
                "puente_inicial = \"PENDIENTE(usuario)\"",
                &format!("puente_inicial = \"{}:0\"", "cd".repeat(48)),
            );
        let c = ConfigMiembro::de_texto(&t).unwrap();
        assert!(c.servidor.escuchar.ip().is_loopback());
        assert!(ej.contains(&format!("m0:{}\"]", crate::METODOS.join(","))));
        assert!(ConfigMiembro::de_texto(ej).is_err());
    }

    #[test]
    fn solo_regtest_y_loopback() {
        let base = |red: &str, escuchar: &str| {
            format!(
                "[servidor]\nred = '{red}'\nescuchar = '{escuchar}'\nrpc_usuario = 'm'\n\
                 rpc_contrasena_archivo = 'c'\n[miembro]\ndatos = 'd'\nllave_archivo = 'l'\n\
                 clave_coordinador_archivo = 'k'\nfederacion_llaves = 'f'\nconsejo_llaves = 'c'\n\
                 k = 11\nk_consejo = 5\nt_r = 40\nt_d = 60\ncuenta_tarifas = '{}'\n\
                 puente_inicial = '{}:0'\n",
                "aa".repeat(48),
                "bb".repeat(48)
            )
        };
        assert!(ConfigMiembro::de_texto(&base("regtest", "127.0.0.1:1")).is_ok());
        assert!(ConfigMiembro::de_texto(&base("testnet", "127.0.0.1:1")).is_err());
        assert!(ConfigMiembro::de_texto(&base("mainnet", "127.0.0.1:1")).is_err());
        let e = ConfigMiembro::de_texto(&base("regtest", "0.0.0.0:1"));
        assert!(e.is_err());
    }
}
