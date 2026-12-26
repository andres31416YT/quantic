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
    MAX_REORG, codigo,
    puente::{Deposito, Parametros, Publicacion, Puente, huella_lote},
};
use quantic_primitives::{Decodable, Encodable, Hash48, Transaction};
use quantic_script::leaf::policy_key_hash;
use quantic_web::{Servidor, ServidorToml, cabeceras};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use crate::{
    CSP, PorRpc, autenticacion as aut, c_dep, disco::Disco, h48, leer_firmantes, leer_llaves,
    outpoint, tasa_maxima, tasa_tope, texto,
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

/// Altura a la que cuentan los lotes `v` sin altura (ver [`Firmados::fijar_altura_v`]).
const ALTURA_V: &str = "firmados-v.altura";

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
    /// Tope absoluto de la tasa, en quanta/vB: firma hasta el doble de la mínima de su nodo o
    /// hasta este tope, lo que sea mayor. El mismo en toda la federación.
    #[serde(default = "tasa_tope")]
    tasa_tope: u64,
    /// Tarifa total, en quanta, que firma como mucho en los lotes de [`VENTANA_GASTO`]
    /// bloques de su nodo (`docs/l2/federada.md` § 13).
    #[serde(default = "limite_tarifas")]
    limite_tarifas: u64,
    /// Bloques de la ventana del límite ([`VENTANA_GASTO`] por defecto).
    #[serde(default = "ventana_gasto")]
    ventana_gasto: u64,
}

fn ventana_gasto() -> u64 {
    VENTANA_GASTO
}

fn limite_tarifas() -> u64 {
    LIMITE_TARIFAS_POR_DEFECTO
}

/// Bloques de la ventana móvil del límite de gasto: un día con bloques de 120 s.
pub const VENTANA_GASTO: u64 = 720;

/// Límite por defecto de la tarifa total que un miembro firma en [`VENTANA_GASTO`] bloques, en
/// quanta: 12 QTIC (`docs/l2/federada.md` § 13).
pub const LIMITE_TARIFAS_POR_DEFECTO: u64 = 1_200_000_000;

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
            t.miembro.tasa_tope > 0,
            "tasa_tope tiene que ser mayor que 0"
        );
        ensure!(
            t.miembro.limite_tarifas > 0,
            "limite_tarifas tiene que ser mayor que 0"
        );
        ensure!(
            t.miembro.ventana_gasto > 0,
            "ventana_gasto tiene que ser mayor que 0"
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
    /// Firmas de una sola transacción: las líneas de antes (`n hash`) y los números dudosos.
    /// Esos números no admiten reemplazos.
    mapa: BTreeMap<u64, Hash48>,
    /// Firmas con versiones (`v n huella hash tarifa`): la huella del lote y, por versión, el
    /// hash de su transacción y su tarifa, en el orden en que se firmaron. Un número está en
    /// `mapa` o aquí, nunca en los dos.
    versiones: BTreeMap<u64, (Hash48, Vec<(Hash48, u64)>)>,
    /// Altura del nodo del miembro al firmar la última versión de cada lote, de las líneas
    /// `w` (ver [`Firmados::gasto_en_ventana`]). Las líneas `v` no la tienen.
    alturas: BTreeMap<u64, u64>,
    /// La altura a la que cuentan como firmados los lotes `v` sin altura posteriores a la
    /// última `w`: la del nodo la primera vez que los abrió esta versión (ver
    /// [`Firmados::fijar_altura_v`]). `None`: cuentan siempre.
    altura_v: Option<u64>,
    /// Suma de comprobación de la última línea (ceros si no hay ninguna).
    cadena: [u8; MARCA_BYTES],
    /// Una anotación falló y no se pudo deshacer: no se firma nada más hasta reiniciar.
    roto: bool,
}

/// Bytes de la suma de comprobación de cada línea de `firmados.reg`.
const MARCA_BYTES: usize = 16;

/// Largo en hexadecimal de la suma de una línea de `firmados.reg`.
const SUMA_HEX: usize = 2 * MARCA_BYTES;

/// Una línea de `firmados.reg`, sin su suma.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Linea {
    /// `n hash suma`: una firma de una sola transacción (o un número dudoso).
    Simple(u64, Hash48),
    /// `v n huella hash tarifa suma`: una versión de un lote, sin la altura (las anotó una
    /// versión anterior del miembro; ya no se escriben).
    Version(u64, Version),
    /// `w n huella hash tarifa altura suma`: una versión de un lote y la altura del nodo del
    /// miembro al firmarla, para el límite de gasto (§ 13).
    Firmada(u64, Version, u64),
}

impl Linea {
    /// Suma de comprobación: 16 bytes de SHA3-384 etiquetado sobre la suma de la línea
    /// anterior y todos los campos, también el número. Cada clase de línea tiene su etiqueta,
    /// así que una no puede pasar por la otra. Cambiar un byte de cualquier línea, o quitar una
    /// que no sea la última, se nota al abrir.
    fn suma(&self, anterior: &[u8; MARCA_BYTES]) -> [u8; MARCA_BYTES] {
        let mut b = Vec::with_capacity(32 + MARCA_BYTES + 8 + 48 * 2 + 8);
        match self {
            Linea::Simple(n, h) => {
                b.extend_from_slice(b"QTC-L2-FIRMADOS-MARCA-v1");
                b.extend_from_slice(anterior);
                b.extend_from_slice(&n.to_le_bytes());
                b.extend_from_slice(&h.0);
            }
            Linea::Version(n, v) => {
                b.extend_from_slice(b"QTC-L2-FIRMADOS-VERSION-v1");
                b.extend_from_slice(anterior);
                b.extend_from_slice(&n.to_le_bytes());
                b.extend_from_slice(&v.huella.0);
                b.extend_from_slice(&v.tx.0);
                b.extend_from_slice(&v.tarifa.to_le_bytes());
            }
            Linea::Firmada(n, v, altura) => {
                b.extend_from_slice(b"QTC-L2-FIRMADOS-VERSION-v2");
                b.extend_from_slice(anterior);
                b.extend_from_slice(&n.to_le_bytes());
                b.extend_from_slice(&v.huella.0);
                b.extend_from_slice(&v.tx.0);
                b.extend_from_slice(&v.tarifa.to_le_bytes());
                b.extend_from_slice(&altura.to_le_bytes());
            }
        }
        let d = sha3_384(&b);
        let mut m = [0; MARCA_BYTES];
        m.copy_from_slice(&d.0[..MARCA_BYTES]);
        m
    }

    /// Los campos, sin la suma.
    fn campos(&self) -> String {
        match self {
            Linea::Simple(n, h) => format!("{n} {}", hex::encode(h.0)),
            Linea::Version(n, v) => format!(
                "v {n} {} {} {}",
                hex::encode(v.huella.0),
                hex::encode(v.tx.0),
                v.tarifa
            ),
            Linea::Firmada(n, v, altura) => format!(
                "w {n} {} {} {} {altura}",
                hex::encode(v.huella.0),
                hex::encode(v.tx.0),
                v.tarifa
            ),
        }
    }

    /// La línea completa, con su suma y el salto.
    fn texto(&self, anterior: &[u8; MARCA_BYTES]) -> String {
        format!("{} {}\n", self.campos(), hex::encode(self.suma(anterior)))
    }

    /// Lee los campos de una línea sin suma, solo en forma canónica.
    fn de_campos(l: &str) -> Option<Self> {
        let c: Vec<&str> = l.split(' ').collect();
        let numero = |s: &str| s.parse::<u64>().ok().filter(|v| v.to_string() == s);
        let hash = |s: &str| h48(s).filter(|x| hex::encode(x.0) == s);
        match c.as_slice() {
            [n, h] => Some(Linea::Simple(numero(n)?, hash(h)?)),
            ["v", n, huella, tx, tarifa] => Some(Linea::Version(
                numero(n)?,
                Version {
                    huella: hash(huella)?,
                    tx: hash(tx)?,
                    tarifa: numero(tarifa)?,
                },
            )),
            ["w", n, huella, tx, tarifa, altura] => Some(Linea::Firmada(
                numero(n)?,
                Version {
                    huella: hash(huella)?,
                    tx: hash(tx)?,
                    tarifa: numero(tarifa)?,
                },
                numero(altura)?,
            )),
            _ => None,
        }
    }
}

/// Lee la línea `numero`-ésima de `firmados.reg`, con `anterior` la suma de la línea de antes.
/// Exige la forma canónica y que la suma cuadre.
fn leer_linea(
    l: &str,
    anterior: &[u8; MARCA_BYTES],
    numero: usize,
) -> anyhow::Result<(Linea, [u8; MARCA_BYTES])> {
    if Linea::de_campos(l).is_some() {
        anyhow::bail!(
            "{FIRMADOS}: la línea {numero} es del formato anterior, sin suma de comprobación. No se \
             arranca: un dígito cambiado en esas líneas no se nota. Revísalas y conviértelas una \
             vez con quantic-l2-miembro --migrar-firmados (docs/l2/servicio.md, «Miembros \
             separados»)"
        );
    }
    let mala = || format!("{FIRMADOS}: línea {numero} mal formada: no se arranca");
    let (campos, suma) = l.rsplit_once(' ').with_context(mala)?;
    let linea = Linea::de_campos(campos).with_context(mala)?;
    let m = linea.suma(anterior);
    ensure!(
        suma == hex::encode(m),
        "{FIRMADOS}: la suma de la línea {numero} no cuadra: el registro está dañado y este \
         miembro podría firmar dos lotes con el mismo número. No se arranca. Si no se puede \
         recuperar, apártalo y arranca una vez con --rehacer-firmados (docs/l2/servicio.md, \
         «Miembros separados»)"
    );
    Ok((linea, m))
}

/// Si `t` puede ser el comienzo de una línea con suma cortada al escribirla: los primeros
/// campos de una línea bien formada, el último quizás incompleto, y menos hexadecimal que una
/// suma entera.
fn comienzo_de_linea(t: &str) -> bool {
    #[derive(Clone, Copy)]
    enum Campo {
        V,
        W,
        Digitos,
        Hash,
        Suma,
    }
    let es_hex = |s: &str| s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let digitos = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let encaja = |forma: &[Campo]| {
        let c: Vec<&str> = t.split(' ').collect();
        if c.len() > forma.len() {
            return false;
        }
        c.iter().enumerate().all(|(i, s)| {
            let ultimo = i + 1 == c.len();
            match forma[i] {
                Campo::V => *s == "v" || (ultimo && s.is_empty()),
                Campo::W => *s == "w" || (ultimo && s.is_empty()),
                Campo::Digitos => digitos(s) && (ultimo || !s.is_empty()),
                Campo::Hash => es_hex(s) && (s.len() == 96 || (ultimo && s.len() < 96)),
                Campo::Suma => es_hex(s) && s.len() < SUMA_HEX,
            }
        })
    };
    use Campo::*;
    encaja(&[Digitos, Hash, Suma])
        || encaja(&[V, Digitos, Hash, Hash, Digitos, Suma])
        || encaja(&[W, Digitos, Hash, Hash, Digitos, Digitos, Suma])
}

/// Convierte un `firmados.reg` del formato anterior (líneas sin suma) al de ahora, una vez y a
/// pedido del operador (`quantic-l2-miembro --migrar-firmados`). Guarda el original en
/// `firmados.reg.sin-suma`. No arregla nada: si el archivo no es entero del formato anterior,
/// bien formado, no lo toca. Lo que diga ese archivo se da por bueno, así que el operador tiene
/// que revisarlo antes (cada número tiene que ser el de un lote que firmó). El archivo nuevo se
/// vuelve a leer como al arrancar antes de reemplazar el original.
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
    let mut nuevo = String::new();
    let mut cadena = [0; MARCA_BYTES];
    let mut n = 0;
    for (i, l) in t.lines().enumerate() {
        let linea = Linea::de_campos(l).with_context(|| {
            format!(
                "{FIRMADOS}: la línea {} no es del formato anterior: no se migra",
                i + 1
            )
        })?;
        nuevo.push_str(&linea.texto(&cadena));
        cadena = linea.suma(&cadena);
        n += 1;
    }
    // Las mismas comprobaciones que al arrancar (números repetidos, huellas, versiones).
    let prueba = dir.join(format!("{FIRMADOS}.nuevo"));
    let _ = std::fs::remove_file(&prueba);
    crear_sincronizado(&prueba, nuevo.as_bytes())?;
    if let Err(e) = Firmados::leer(&prueba, &nuevo) {
        let _ = std::fs::remove_file(&prueba);
        return Err(e.context("no se migra"));
    }
    std::fs::copy(&ruta, &copia)
        .with_context(|| format!("no se pudo copiar a {}", copia.display()))?;
    std::fs::rename(&prueba, &ruta)
        .with_context(|| format!("no se pudo reemplazar {}", ruta.display()))?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(n)
}

/// Versiones como mucho de un mismo lote: la original y tres reemplazos por tarifa
/// (`docs/l2/federada.md` § 11, salida D).
pub const MAX_VERSIONES: usize = 4;

/// Lo que un miembro anota de una versión del lote antes de firmarla.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Version {
    /// [`quantic_l2_federada::puente::huella_lote`] de su transacción.
    huella: Hash48,
    /// `sha3_384` de la transacción sin testigos.
    tx: Hash48,
    /// Lo que paga de tarifa.
    tarifa: u64,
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
    /// Se llegó al límite de gasto en tarifas (§ 13): no se firma hasta que salgan lotes de
    /// la ventana.
    Limite(String),
}

/// Con qué se comprueba el límite de gasto al firmar: la altura del nodo del miembro y el
/// límite de la tarifa total en [`VENTANA_GASTO`] bloques.
#[derive(Clone, Copy, Debug)]
struct Ventana {
    altura: u64,
    /// Bloques de la ventana.
    bloques: u64,
    /// `None`: sin límite (solo pruebas y fuzzing).
    limite: Option<u64>,
}

/// Sin límite de gasto: solo para pruebas y fuzzing.
#[cfg(any(test, feature = "fuzzing"))]
const SIN_LIMITE: Ventana = Ventana {
    altura: 0,
    bloques: VENTANA_GASTO,
    limite: None,
};

impl Firmados {
    /// Abre el registro y lo lee con [`Firmados::leer`]. Cualquier error al leer impide arrancar.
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
                    let l = Linea::Simple(siguiente, DUDOSO);
                    cadena = l.suma(&cadena);
                    l.texto(&[0; MARCA_BYTES])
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
                    versiones: BTreeMap::new(),
                    alturas: BTreeMap::new(),
                    altura_v: None,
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
        Self::leer(&ruta, &t)
    }

    /// Lee el texto `t` del registro en `ruta`: cada línea es `n hash suma` o
    /// `v n huella hash tarifa suma` (ver [`Linea::suma`]). Una línea completa mal formada o
    /// cuya suma no cuadra impide arrancar, también si es la última. Una última línea sin
    /// terminar solo se corta si puede ser una escritura cortada (el comienzo de una línea bien
    /// formada): esa firma no se llegó a dar, porque se anota y se sincroniza antes. Si es una
    /// línea entera y buena sin el salto, se da por anotada. Las líneas del formato anterior,
    /// sin suma, impiden arrancar (ver [`migrar_firmados`]).
    fn leer(ruta: &Path, t: &str) -> anyhow::Result<Self> {
        let mut f = Self {
            ruta: ruta.to_path_buf(),
            mapa: BTreeMap::new(),
            versiones: BTreeMap::new(),
            alturas: BTreeMap::new(),
            altura_v: None,
            cadena: [0; MARCA_BYTES],
            roto: false,
        };
        let lineas: Vec<&str> = t.split('\n').collect();
        let hasta = lineas.len() - 1; // la última es la parte tras el último '\n'
        for (i, l) in lineas[..hasta].iter().enumerate() {
            let (linea, m) = leer_linea(l, &f.cadena, i + 1)?;
            f.cargar(linea)?;
            f.cadena = m;
        }
        let cola = lineas[hasta];
        if !cola.is_empty() {
            if let Ok((linea, m)) = leer_linea(cola, &f.cadena, hasta + 1) {
                // Una línea entera y buena a la que le falta el salto: se da por anotada (no se
                // firma otra cosa con ese número) y se le pone el salto.
                f.cargar(linea)?;
                f.cadena = m;
                let mut a = OpenOptions::new().write(true).open(ruta)?;
                a.seek(std::io::SeekFrom::End(0))?;
                a.write_all(b"\n")?;
                a.sync_all()?;
            } else {
                // Solo se descarta lo que puede ser una escritura cortada. Cualquier otra cosa
                // (un salto cambiado, bytes de más) es un daño y no se arranca: si no, se
                // perdería la firma de la última línea.
                ensure!(
                    comienzo_de_linea(cola),
                    "{FIRMADOS}: la última línea no está terminada y no es una escritura cortada: \
                     el registro está dañado. No se arranca (docs/l2/servicio.md, «Miembros \
                     separados»)"
                );
                let sano = t.len() - cola.len();
                let a = OpenOptions::new().write(true).open(ruta)?;
                a.set_len(sano as u64)?;
                a.sync_all()?;
            }
        }
        Ok(f)
    }

    /// Añade a la memoria una línea leída del registro, con las comprobaciones de siempre.
    fn cargar(&mut self, linea: Linea) -> anyhow::Result<()> {
        match linea {
            Linea::Firmada(n, v, altura) => {
                self.cargar(Linea::Version(n, v))?;
                let a = self.alturas.entry(n).or_insert(altura);
                *a = (*a).max(altura);
            }
            Linea::Version(n, v) => {
                ensure!(
                    !self.mapa.contains_key(&n),
                    "{FIRMADOS}: el lote {n} aparece con y sin versiones"
                );
                let (h, vs) = self.versiones.entry(n).or_insert((v.huella, Vec::new()));
                ensure!(
                    *h == v.huella,
                    "{FIRMADOS}: el lote {n} aparece con dos huellas distintas"
                );
                ensure!(
                    !vs.iter().any(|(t, _)| *t == v.tx),
                    "{FIRMADOS}: una versión del lote {n} aparece dos veces"
                );
                ensure!(
                    vs.len() < MAX_VERSIONES,
                    "{FIRMADOS}: el lote {n} tiene más de {MAX_VERSIONES} versiones"
                );
                vs.push((v.tx, v.tarifa));
            }
            Linea::Simple(n, h) => {
                ensure!(
                    !self.versiones.contains_key(&n) && self.mapa.insert(n, h).is_none(),
                    "{FIRMADOS}: el lote {n} aparece dos veces"
                );
            }
        }
        Ok(())
    }

    /// Cuántas versiones del lote `n` firmó (0 si ninguna).
    fn cuantas(&self, n: u64) -> usize {
        if self.mapa.contains_key(&n) {
            1
        } else {
            self.versiones.get(&n).map_or(0, |(_, v)| v.len())
        }
    }

    /// Cuántos números de lote tiene anotados.
    fn anotados(&self) -> usize {
        self.mapa.len() + self.versiones.len()
    }

    /// Decide si se puede firmar el lote `n` con la transacción `h`, **sin reemplazos** (el
    /// formato de antes), y si es la primera vez lo anota y lo sincroniza antes de firmar. Ya
    /// no se usa para firmar: queda para las pruebas del formato de antes.
    #[cfg(test)]
    fn reservar(&mut self, n: u64, h: Hash48) -> Result<(), NoFirmo> {
        self.reservar_con(n, h, |f, b| {
            f.write_all(b)?;
            f.sync_data()
        })
    }

    /// Decide si se puede firmar la versión `v` del lote `n` y, si es nueva, la anota y la
    /// sincroniza **antes** de firmar. Otra versión del mismo número solo vale si:
    /// - tiene la misma huella (el mismo lote, con otra tarifa);
    /// - paga más tarifa que todas las firmadas;
    /// - no se pasa de [`MAX_VERSIONES`];
    /// - no hay firmado ningún lote posterior.
    ///
    /// Un número anotado con el formato de antes, o dudoso, no admite otra versión.
    ///
    /// Y solo si, con ella, la tarifa de los lotes firmados en la ventana no pasa del límite
    /// (ver [`Firmados::gasto_en_ventana`]).
    fn reservar_version(&mut self, n: u64, v: Version, w: Ventana) -> Result<(), NoFirmo> {
        self.reservar_version_con(n, v, w, |f, b| {
            f.write_all(b)?;
            f.sync_data()
        })
    }

    /// [`Firmados::reservar_version`] sin límite de gasto, a la altura 0: para las pruebas
    /// de las reglas de las versiones y para los arneses de fuzzing.
    #[cfg(any(test, feature = "fuzzing"))]
    fn reservar_sin_limite(&mut self, n: u64, v: Version) -> Result<(), NoFirmo> {
        self.reservar_version(n, v, SIN_LIMITE)
    }

    fn reservar_version_con(
        &mut self,
        n: u64,
        v: Version,
        w: Ventana,
        escribir: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), NoFirmo> {
        self.sano()?;
        if let Some(r) = self.exacta(n, v.tx) {
            return r;
        }
        if let Some((huella, vs)) = self.versiones.get(&n) {
            if vs.iter().any(|(t, _)| *t == v.tx) {
                return Ok(());
            }
            if *huella != v.huella {
                return Err(NoFirmo::Otro(format!(
                    "ya firmé otro lote con el número {n}: no firmo dos"
                )));
            }
            if vs.len() >= MAX_VERSIONES {
                return Err(NoFirmo::Otro(format!(
                    "ya firmé {MAX_VERSIONES} versiones del lote {n}: no firmo más reemplazos"
                )));
            }
            let maxima = vs.iter().map(|(_, t)| *t).max().unwrap_or(0);
            if v.tarifa <= maxima {
                return Err(NoFirmo::Otro(format!(
                    "un reemplazo del lote {n} tiene que pagar más de {maxima} de tarifa, y \
                     paga {}",
                    v.tarifa
                )));
            }
        }
        if let Some(despues) = self.posterior(n) {
            return Err(NoFirmo::Otro(format!(
                "ya firmé el lote {despues}, posterior al {n}: no firmo otra versión del {n}"
            )));
        }
        // Un reemplazo cuenta una sola vez, con la tarifa mayor: la de esta versión, que es
        // mayor que las de antes.
        let otros = self.gasto_en_ventana(w.altura, w.bloques, Some(n));
        let con_este = otros + u128::from(v.tarifa);
        if let Some(limite) = w.limite
            && con_este > u128::from(limite)
        {
            return Err(NoFirmo::Limite(format!(
                "límite de gasto: los lotes que firmé en los últimos {} bloques pagan {otros} \
                 quanta de tarifa y el {n} paga {}; el límite es {} (§ 13). No firmo hasta que \
                 salgan lotes de la ventana",
                w.bloques, v.tarifa, limite
            )));
        }
        self.anotar(Linea::Firmada(n, v, w.altura), escribir)?;
        self.versiones
            .entry(n)
            .or_insert((v.huella, Vec::new()))
            .1
            .push((v.tx, v.tarifa));
        let a = self.alturas.entry(n).or_insert(w.altura);
        *a = (*a).max(w.altura);
        Ok(())
    }

    /// La tarifa total de los lotes firmados en los últimos `bloques` bloques del nodo del
    /// miembro, con la altura `altura`, sin contar el lote `excepto`. Cada lote cuenta una vez,
    /// con la tarifa mayor de sus versiones, se haya confirmado o no; sale de la ventana
    /// `bloques` bloques después de firmar su última versión. Si una reorganización
    /// baja la altura, quedan más lotes dentro: nunca menos.
    ///
    /// Todo sale del registro, que se sincroniza antes de firmar, y de su propio nodo: nada de
    /// lo que diga el coordinador. Las líneas `v`, sin altura, se dan por firmadas a la altura
    /// del lote siguiente que la tenga (se firman en orden), o dentro de la ventana si no hay
    /// ninguno. Las de una sola transacción (el formato de antes de los reemplazos, también las
    /// migradas, y los números dudosos) no tienen tarifa anotada y no cuentan.
    /// Los lotes con versiones sin altura (líneas `v`) después de la última línea `w`, y su
    /// tarifa: cuentan dentro de la ventana hasta que el miembro firme un lote con altura.
    fn sin_altura(&self) -> (usize, u128) {
        let mut n = 0;
        let mut total = 0u128;
        for (k, (_, vs)) in self.versiones.iter().rev() {
            if self.alturas.contains_key(k) {
                break;
            }
            n += 1;
            total += u128::from(vs.iter().map(|(_, t)| *t).max().unwrap_or(0));
        }
        (n, total)
    }

    /// Fija [`Firmados::altura_v`] desde `firmados-v.altura`, en la carpeta del registro: si
    /// no existe, lo crea, sincronizado, con `altura_nodo`. Los lotes `v` se firmaron antes de
    /// esa altura, así que contarlos ahí nunca deja menos dentro de la ventana; y como queda en
    /// disco, un reinicio no los vuelve a meter. Si el archivo se pierde, se vuelve a crear con
    /// la altura de ese momento, que es mayor: cuentan más tiempo, nunca menos. Devuelve la
    /// altura.
    fn fijar_altura_v(&mut self, altura_nodo: u64) -> anyhow::Result<u64> {
        let ruta = self.ruta.with_file_name(ALTURA_V);
        let a = match std::fs::read_to_string(&ruta) {
            Ok(t) => {
                let t = t.trim_end_matches('\n');
                t.parse::<u64>()
                    .ok()
                    .filter(|v| v.to_string() == t)
                    .with_context(|| format!("{} mal formado: no se arranca", ruta.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                crear_sincronizado(&ruta, format!("{altura_nodo}\n").as_bytes())?;
                altura_nodo
            }
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("no se pudo leer {}: no se arranca", ruta.display()));
            }
        };
        self.altura_v = Some(a);
        Ok(a)
    }

    fn gasto_en_ventana(&self, altura: u64, bloques: u64, excepto: Option<u64>) -> u128 {
        let mut total = 0u128;
        let mut siguiente: Option<u64> = None;
        for (n, (_, vs)) in self.versiones.iter().rev() {
            let firmado = self.alturas.get(n).copied().or(siguiente).or(self.altura_v);
            if let Some(a) = self.alturas.get(n) {
                siguiente = Some(*a);
            }
            let dentro = firmado.is_none_or(|a| a.saturating_add(bloques) > altura);
            if dentro && Some(*n) != excepto {
                total += u128::from(vs.iter().map(|(_, t)| *t).max().unwrap_or(0));
            }
        }
        total
    }

    /// El primer número firmado después de `n`, si hay.
    fn posterior(&self, n: u64) -> Option<u64> {
        let a = self.mapa.range(n + 1..).next().map(|(k, _)| *k);
        let b = self.versiones.range(n + 1..).next().map(|(k, _)| *k);
        a.into_iter().chain(b).min()
    }

    fn sano(&self) -> Result<(), NoFirmo> {
        if self.roto {
            return Err(NoFirmo::Disco(anyhow::anyhow!(
                "{FIRMADOS} quedó con una escritura a medias que no se pudo deshacer: no se \
                 firma nada más hasta reiniciar"
            )));
        }
        Ok(())
    }

    /// Si `n` está anotado sin versiones: `Some(Ok)` si es la transacción `h`, si no
    /// `Some(Err)`. `None` si no está en `mapa`.
    fn exacta(&self, n: u64, h: Hash48) -> Option<Result<(), NoFirmo>> {
        match self.mapa.get(&n) {
            Some(otra) if *otra == DUDOSO => Some(Err(NoFirmo::Otro(format!(
                "no sé si ya firmé un lote {n} ({FIRMADOS} se rehízo): no firmo ese número"
            )))),
            Some(otra) if *otra != h => Some(Err(NoFirmo::Otro(format!(
                "ya firmé otro lote con el número {n}: no firmo dos"
            )))),
            Some(_) => Some(Ok(())),
            None => None,
        }
    }

    /// Añade `linea`, con su suma, al final del registro y la sincroniza. Si falla, la deshace;
    /// si ni eso se puede, no se firma nada más hasta reiniciar.
    fn anotar(
        &mut self,
        linea: Linea,
        escribir: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), NoFirmo> {
        let texto = linea.texto(&self.cadena);
        let r = (|| {
            // Sin `create`: si el registro desapareció, no se firma. Sin `append`: en Windows
            // quita el permiso de escritura que necesita `set_len` para deshacer, así que se
            // abre para escribir y se escribe al final (un solo proceso usa la carpeta, #136).
            let mut f = OpenOptions::new().write(true).open(&self.ruta)?;
            let largo = f.seek(std::io::SeekFrom::End(0))?;
            if let Err(e) = escribir(&mut f, texto.as_bytes()) {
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
        self.cadena = linea.suma(&self.cadena);
        Ok(())
    }

    #[cfg(test)]
    fn reservar_con(
        &mut self,
        n: u64,
        h: Hash48,
        escribir: impl FnOnce(&mut std::fs::File, &[u8]) -> std::io::Result<()>,
    ) -> Result<(), NoFirmo> {
        self.sano()?;
        if let Some(r) = self.exacta(n, h) {
            return r;
        }
        if let Some((_, vs)) = self.versiones.get(&n) {
            return if vs.iter().any(|(t, _)| *t == h) {
                Ok(())
            } else {
                Err(NoFirmo::Otro(format!(
                    "ya firmé otro lote con el número {n}: no firmo dos"
                )))
            };
        }
        self.anotar(Linea::Simple(n, h), escribir)?;
        self.mapa.insert(n, h);
        Ok(())
    }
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
    /// El puente antes del último lote: para firmar o seguir otra versión de ese lote
    /// (`docs/l2/federada.md` § 11, salida D). `None` sin lotes.
    anterior: Option<Puente>,
    firmados: Firmados,
    /// Lotes de los que este miembro vio más de una versión publicada (en esta ejecución).
    con_versiones: std::collections::BTreeSet<u64>,
}

/// Un miembro en marcha.
pub struct Miembro {
    rpc: Rpc,
    disco: Disco,
    llave: hybrid::SecretKey,
    indice: usize,
    clave: Vec<u8>,
    /// Tope absoluto de la tasa (ver [`tasa_maxima`]).
    tasa_tope: u64,
    /// Ver [`LIMITE_TARIFAS_POR_DEFECTO`].
    limite_tarifas: u64,
    /// Ver [`VENTANA_GASTO`].
    ventana_gasto: u64,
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
        // Para las pruebas: un miembro que dio su tasa (`/tasa`) y se cae al pedirle la firma.
        crate::punto_de_prueba("al-firmar");
        let minima = Cartera::tasa_minima(&self.rpc)
            .await
            .map_err(|e| Falla(StatusCode::BAD_GATEWAY, format!("nodo: {e:#}")))?;
        let altura = self
            .rpc
            .call("getblockchaininfo", vec![])
            .await
            .ok()
            .and_then(|v| v["blocks"].as_u64())
            .ok_or_else(|| Falla(StatusCode::BAD_GATEWAY, "nodo: sin altura".into()))?;
        let maxima = tasa_maxima(minima, self.tasa_tope);
        if p.tasa < minima || p.tasa > maxima {
            return Err(mala(format!(
                "tasa {} fuera de lo aceptado ({minima} a {maxima} según mi nodo y el tope {})",
                p.tasa, self.tasa_tope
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
        // Un lote sin nada solo gasta tarifa del sobrante (§ 13).
        if txs.is_empty() && barrer.is_empty() {
            return Err(mala(
                "un lote sin transacciones ni depósitos que barrer solo gasta tarifa: no lo firmo",
            ));
        }
        let pedida = hex::decode(&p.tx)
            .ok()
            .and_then(|b| Transaction::from_bytes(&b).ok())
            .ok_or_else(|| mala("la transacción de lote está mal formada"))?;
        let mut i = self.interno.lock().await;
        let sig = Self::siguiente(&i);
        if p.lote > sig {
            return Err(conflicto(json!({ "falta_desde": sig })));
        }
        // Otra versión del último lote publicado (reemplazo por tarifa): se rehace sobre el
        // puente de antes de ese lote.
        let reemplazo = p.lote + 1 == sig;
        if p.lote < sig && !reemplazo {
            return Err(conflicto(
                json!({ "error": format!("el lote {} ya se publicó", p.lote) }),
            ));
        }
        let h = PorRpc(&self.rpc);
        // Después de un lote con varias versiones, el siguiente espera a que sea firme: si no,
        // una reorganización que confirme otra versión lo dejaría sin valor (§ 11, salida D).
        if !reemplazo && sig > 0 && self.esperar_firme(&i, sig - 1, &h) {
            return Err(conflicto(json!({ "error": format!(
                "el lote {} tuvo más de una versión: no firmo el {sig} hasta que tenga más de \
                 {MAX_REORG} confirmaciones",
                sig - 1
            ) })));
        }
        // Para un lote ya publicado, cualquier rechazo sigue siendo un conflicto que lo dice,
        // como antes de que hubiera versiones.
        let rechazo = |m: String| {
            if reemplazo {
                conflicto(json!({ "error": format!(
                    "el lote {} ya se publicó y esta no es otra versión suya: {m}",
                    p.lote
                ) }))
            } else {
                mala(m)
            }
        };
        let base = if reemplazo {
            i.anterior
                .clone()
                .ok_or_else(|| rechazo("no tengo el estado anterior al lote".into()))?
        } else {
            i.puente.clone()
        };
        let prop = base
            .proponer(txs, &barrer, &h, p.tasa)
            .map_err(|e| rechazo(format!("el lote no vale para mí: {e}")))?;
        if prop.lote.encabezado.numero != p.lote {
            return Err(rechazo("el número del lote no es el que sigue".into()));
        }
        let mia = prop.gasto.tx.to_bytes();
        if mia != pedida.to_bytes() {
            return Err(rechazo(
                "la transacción de lote no es la que resulta del lote: no la firmo".into(),
            ));
        }
        let version = Version {
            huella: huella_lote(p.lote, &prop.gasto.tx)
                .ok_or_else(|| rechazo("la transacción de lote no tiene salidas".into()))?,
            tx: sha3_384(&mia),
            tarifa: prop
                .gasto
                .tarifa()
                .ok_or_else(|| rechazo("la transacción de lote paga más de lo que gasta".into()))?,
        };
        i.firmados
            .reservar_version(
                p.lote,
                version,
                Ventana {
                    altura,
                    bloques: self.ventana_gasto,
                    limite: Some(self.limite_tarifas),
                },
            )
            .map_err(|e| match e {
                NoFirmo::Otro(m) => conflicto(json!({ "error": m })),
                NoFirmo::Limite(m) => {
                    eprintln!("AVISO: lote {}: {m}", p.lote);
                    conflicto(json!({ "error": m, "limite_gasto": true }))
                }
                NoFirmo::Disco(e) => Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
            })?;
        let (indice, partes) = prop
            .gasto
            .firmar(&self.llave)
            .map_err(|e| Falla(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        debug_assert_eq!(indice, self.indice);
        if reemplazo {
            crate::punto_de_prueba("firmado-otra-vez");
            eprintln!(
                "lote {} firmado otra vez, con tarifa {}",
                p.lote, version.tarifa
            );
        } else {
            eprintln!("lote {} firmado", p.lote);
        }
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
            // Ya la tengo: tiene que ser la misma, u otra versión del último lote.
            let guardada = self
                .disco
                .lote(n)
                .map_err(|e| Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
            if guardada.as_deref() == Some(&b[..]) {
                return Ok(json!({ "lote": n }));
            }
            if n + 1 == sig && conocida {
                return self.otra_version(&mut i, n, guardada.as_deref(), &p);
            }
            return Err(conflicto(
                json!({ "error": format!("ya tengo otro lote {n}") }),
            ));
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
        i.anterior = Some(std::mem::replace(&mut i.puente, nuevo));
        eprintln!("lote {n} publicado y verificado");
        Ok(json!({ "lote": n }))
    }

    /// ¿Hay que esperar a que el lote `n` sea firme antes de firmar el siguiente? Sí, si este
    /// miembro firmó o vio más de una versión de `n` y la que sigue no tiene más de
    /// `MAX_REORG` confirmaciones. El coordinador lo exige para todos (§ 11, salida D).
    fn esperar_firme(&self, i: &Interno, n: u64, h: &PorRpc<'_>) -> bool {
        use quantic_l2_federada::puente::Hechos;
        if i.firmados.cuantas(n) <= 1 && !i.con_versiones.contains(&n) {
            return false;
        }
        let txid = i.puente.vigente().0.txid;
        h.confirmaciones(&txid).is_none_or(|c| c <= MAX_REORG)
    }

    /// Sigue otra versión `p` del último lote `n`, la que esté en la cadena o en la mempool de
    /// su nodo: tiene que ser el mismo lote (misma huella) y no puede haber firmado ninguno
    /// posterior. Se rehace el puente desde el de antes de `n` y se guarda en disco.
    fn otra_version(
        &self,
        i: &mut Interno,
        n: u64,
        guardada: Option<&[u8]>,
        p: &Publicacion,
    ) -> Result<Value, Falla> {
        let vieja = guardada
            .and_then(|g| codigo::publicacion_de_bytes(g).ok())
            .ok_or_else(|| conflicto(json!({ "error": format!("ya tengo otro lote {n}") })))?;
        let misma = huella_lote(n, &vieja.tx).is_some()
            && huella_lote(n, &vieja.tx) == huella_lote(n, &p.tx)
            && vieja.lote.encabezado == p.lote.encabezado
            && vieja.barridos == p.barridos;
        if !misma {
            return Err(conflicto(
                json!({ "error": format!("ya tengo otro lote {n}") }),
            ));
        }
        if let Some(d) = i.firmados.posterior(n) {
            return Err(conflicto(json!({ "error": format!(
                "ya firmé el lote {d}: no sigo otra versión del {n}"
            ) })));
        }
        let h = PorRpc(&self.rpc);
        let mut nuevo = i
            .anterior
            .clone()
            .ok_or_else(|| conflicto(json!({ "error": "no tengo el estado anterior al lote" })))?;
        nuevo
            .reaplicar(p, &h)
            .map_err(|e| mala(format!("la otra versión no vale para mí: {e}")))?;
        self.disco
            .reemplazar_lote(n, p)
            .map_err(|e| Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        crate::punto_de_prueba("sigo-otra-version");
        i.puente = nuevo;
        i.con_versiones.insert(n);
        eprintln!(
            "lote {n}: sigo otra versión, {}",
            hex::encode(quantic_crypto::ids::txid(&p.tx).0)
        );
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

/// `POST /tasa` (autenticada, cuerpo vacío): la tasa mínima del nodo de este miembro, para que
/// el coordinador elija la del lote (`docs/l2/federada.md` § 12).
async fn tasa(State(s): State<Servido>, h: HeaderMap, cuerpo: Bytes) -> Response {
    let s2 = s.clone();
    autenticado(&s, "POST", "/tasa", &h, &cuerpo, || async move {
        let minima = Cartera::tasa_minima(&s2.rpc)
            .await
            .map_err(|e| Falla(StatusCode::BAD_GATEWAY, format!("nodo: {e:#}")))?;
        Ok(json!({ "tasa_minima": tasa_de_prueba(minima) }))
    })
    .await
}

/// Solo en compilaciones de depuración, para las pruebas: con `QUANTIC_L2_PRUEBA_TASA=<n>`, el
/// miembro dice que su mínima es `n` (miente). En producción devuelve `minima` tal cual.
fn tasa_de_prueba(minima: u64) -> u64 {
    #[cfg(debug_assertions)]
    if let Some(n) = std::env::var("QUANTIC_L2_PRUEBA_TASA")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return n;
    }
    minima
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
        "firmados": i.firmados.anotados(),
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
    // De a uno, sin tenerlos todos en memoria; `anterior` es el puente antes del último.
    let mut anterior = None;
    disco.recorrer_lotes(|p, ultimo| {
        if ultimo {
            anterior = Some(puente.clone());
        }
        puente.reaplicar(&p, &h).with_context(|| {
            format!(
                "el lote {} guardado no se puede volver a aplicar",
                p.lote.encabezado.numero
            )
        })?;
        Ok(())
    })?;
    let siguiente = puente.ultimo().map_or(0, |e| e.numero + 1);
    let mut firmados = Firmados::abrir(&m.datos, nueva, siguiente, rehacer_firmados)?;
    eprintln!(
        "miembro {indice}: {} lotes cargados, {} firmas anotadas",
        puente.ultimo().map_or(0, |e| e.numero + 1),
        firmados.anotados()
    );
    let (sin, gasto) = firmados.sin_altura();
    if sin > 0 {
        let altura = rpc
            .call("getblockchaininfo", vec![])
            .await
            .ok()
            .and_then(|v| v["blocks"].as_u64())
            .context("nodo: sin altura")?;
        let desde = firmados.fijar_altura_v(altura)?;
        eprintln!(
            "AVISO: {FIRMADOS} tiene {sin} lotes del formato anterior (líneas v, sin altura) \
             después del último con altura: sus {gasto} quanta de tarifa cuentan dentro de la \
             ventana del límite de gasto como firmados a la altura {desde}, hasta la {} \
             (docs/l2/federada.md § 13)",
            desde.saturating_add(m.ventana_gasto)
        );
    }
    let miembro = Arc::new(Miembro {
        rpc,
        disco,
        llave,
        indice,
        clave,
        tasa_tope: m.tasa_tope,
        limite_tarifas: m.limite_tarifas,
        ventana_gasto: m.ventana_gasto,
        interno: Mutex::new(Interno {
            puente,
            anterior,
            firmados,
            con_versiones: Default::default(),
        }),
        turnos: Semaphore::new(A_LA_VEZ),
    });
    let app = Router::new()
        .route("/estado", get(estado))
        .route("/lote/{n}", get(lote))
        .route("/firmar", post(firmar))
        .route("/tasa", post(tasa))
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

/// Puntos de entrada para `cargo fuzz` (feature `fuzzing`), ver [`crate::fuzz`].
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzz {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

    use super::*;

    /// Un pedido de firma, decodificado como en [`Miembro::firmar`] antes de mirar el nodo.
    pub fn pide_firma(data: &[u8]) {
        let Ok(p) = serde_json::from_slice::<PideFirma>(data) else {
            return;
        };
        for t in &p.txs {
            if let Some(f) = hex::decode(t)
                .ok()
                .and_then(|b| codigo::firmada_de_bytes(&b).ok())
            {
                assert_eq!(
                    hex::encode(codigo::firmada_a_bytes(&f)),
                    t.to_ascii_lowercase()
                );
            }
        }
        for d in &p.barrer {
            if let Some(x) = d.deposito() {
                assert_eq!(DepositoJson::de(&x).valor, d.valor);
            }
        }
        if let Some(t) = hex::decode(&p.tx)
            .ok()
            .and_then(|b| Transaction::from_bytes(&b).ok())
        {
            assert!(t.to_bytes().len() <= data.len());
        }
    }

    /// `firmados.reg` arbitrario, como al arrancar el miembro: el primer byte es el número
    /// siguiente al último verificado; el resto, el registro. Se prueba tal cual y, además, con
    /// las sumas recalculadas (cada línea sin su último campo, si sus campos se leen), para que
    /// las mutaciones de números, huellas, hashes y tarifas lleguen a abrirse: con bytes al azar
    /// la suma casi nunca cuadra.
    pub fn firmados(dir: &Path, data: &[u8]) {
        let _ = firmados_abre(dir, data);
    }

    /// Lo mismo que [`firmados`], y dice si se abrió el registro tal cual y si se abrió el de
    /// sumas recalculadas (para contar las entradas de un corpus que llegan a abrirse).
    pub fn firmados_abre(dir: &Path, data: &[u8]) -> (bool, bool) {
        let Some((&sig, contenido)) = data.split_first() else {
            return (false, false);
        };
        let sig = u64::from(sig);
        let tal_cual = comprobar_firmados(dir, sig, contenido);
        let rehecho = con_sumas_recalculadas(contenido)
            .is_some_and(|t| comprobar_firmados(dir, sig, t.as_bytes()));
        (tal_cual, rehecho)
    }

    /// Las líneas de `c`, cada una sin su último campo (la suma), con las sumas recalculadas.
    /// `None` si alguna no se lee o no hay ninguna.
    fn con_sumas_recalculadas(c: &[u8]) -> Option<String> {
        let t = std::str::from_utf8(c).ok()?;
        let mut cadena = [0; MARCA_BYTES];
        let mut out = String::new();
        for l in t.split_terminator('\n') {
            let (campos, _suma) = l.rsplit_once(' ')?;
            let linea = Linea::de_campos(campos)?;
            out.push_str(&linea.texto(&cadena));
            cadena = linea.suma(&cadena);
        }
        (!out.is_empty()).then_some(out)
    }

    /// Abre `contenido` como `firmados.reg` y, si se abre, comprueba lo que no puede pasar
    /// nunca. Dice si se abrió. Si se abre:
    /// - un número de una sola transacción no se firma con otra, y uno dudoso con ninguna;
    /// - un lote con otra huella nunca se firma, y un reemplazo solo con más tarifa y si no hay
    ///   uno posterior;
    /// - lo ya firmado se puede repetir sin anotarlo dos veces;
    /// - una firma nueva se anota, y al reabrir están todas las de antes y esa, nada más.
    fn comprobar_firmados(dir: &Path, sig: u64, contenido: &[u8]) -> bool {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(FIRMADOS), contenido).unwrap();
        let Ok(mut f) = Firmados::abrir(dir, false, sig, false) else {
            return false;
        };
        let (mapa, versiones) = (f.mapa.clone(), f.versiones.clone());
        assert!(f.anotados() <= contenido.len());
        let distinto = |h: &Hash48| {
            let mut o = *h;
            o.0[0] ^= 1;
            o
        };
        // Un número de una sola transacción: ninguna versión con otra transacción; la misma, sí
        // (salvo si es dudoso).
        for (n, h) in &mapa {
            let otra = Version {
                huella: *h,
                tx: distinto(h),
                tarifa: u64::MAX,
            };
            assert!(
                f.reservar_sin_limite(*n, otra).is_err(),
                "otra transacción para {n}"
            );
            let misma = Version {
                huella: *h,
                tx: *h,
                tarifa: 0,
            };
            assert_eq!(
                f.reservar_sin_limite(*n, misma).is_ok(),
                *h != DUDOSO,
                "la misma transacción para {n}"
            );
        }
        let ultimo = mapa.keys().chain(versiones.keys()).copied().max();
        for (n, (huella, vs)) in &versiones {
            let maxima = vs.iter().map(|(_, t)| *t).max().unwrap_or(0);
            let nueva_tx = Hash48([0x5a; 48]);
            if vs.iter().any(|(t, _)| *t == nueva_tx) {
                continue;
            }
            // Un lote con otra huella nunca se firma.
            let otro_lote = Version {
                huella: distinto(huella),
                tx: nueva_tx,
                tarifa: u64::MAX,
            };
            assert!(
                f.reservar_sin_limite(*n, otro_lote).is_err(),
                "otro lote para {n}"
            );
            // Un reemplazo sin más tarifa, tampoco.
            let sin_mas = Version {
                huella: *huella,
                tx: nueva_tx,
                tarifa: maxima,
            };
            assert!(
                f.reservar_sin_limite(*n, sin_mas).is_err(),
                "reemplazo sin más tarifa en {n}"
            );
            // Cada versión ya firmada se puede repetir.
            for (tx, tarifa) in vs {
                let ya = Version {
                    huella: *huella,
                    tx: *tx,
                    tarifa: *tarifa,
                };
                assert!(
                    f.reservar_sin_limite(*n, ya).is_ok(),
                    "repetir una versión de {n}"
                );
            }
            // Con un lote posterior firmado, ni siquiera un reemplazo con más tarifa.
            if f.posterior(*n).is_some() && maxima < u64::MAX {
                let mas = Version {
                    huella: *huella,
                    tx: nueva_tx,
                    tarifa: maxima + 1,
                };
                assert!(
                    f.reservar_sin_limite(*n, mas).is_err(),
                    "reemplazo con uno posterior en {n}"
                );
            }
        }
        // Nada de lo rechazado ni de lo repetido cambió el registro.
        assert_eq!((&f.mapa, &f.versiones), (&mapa, &versiones));
        let esperado_mapa = mapa;
        let mut esperado_versiones = versiones;
        // En el último, un reemplazo con más tarifa vale si no se llegó al máximo de versiones.
        if let Some(n) = ultimo
            && let Some((huella, vs)) = esperado_versiones.get_mut(&n)
        {
            let maxima = vs.iter().map(|(_, t)| *t).max().unwrap_or(0);
            let nueva_tx = Hash48([0x5b; 48]);
            if maxima < u64::MAX && !vs.iter().any(|(t, _)| *t == nueva_tx) {
                let mas = Version {
                    huella: *huella,
                    tx: nueva_tx,
                    tarifa: maxima + 1,
                };
                let r = f.reservar_sin_limite(n, mas);
                assert_eq!(
                    r.is_ok(),
                    vs.len() < MAX_VERSIONES,
                    "reemplazo del último {n}"
                );
                if r.is_ok() {
                    vs.push((nueva_tx, maxima + 1));
                }
            }
        }
        // Un lote nuevo después del último se firma y, al reabrir, está todo y nada más. Antes,
        // con el límite justo en lo ya gastado, no se firma ni se anota.
        let nuevo = ultimo.map_or(Some(sig), |m| m.checked_add(1));
        if let Some(nuevo) = nuevo
            && let Ok(limite) = u64::try_from(f.gasto_en_ventana(0, VENTANA_GASTO, None))
        {
            let v = Version {
                huella: Hash48([0x44; 48]),
                tx: Hash48([0x45; 48]),
                tarifa: 1,
            };
            let w = Ventana {
                altura: 0,
                bloques: VENTANA_GASTO,
                limite: Some(limite),
            };
            assert!(matches!(
                f.reservar_version(nuevo, v, w),
                Err(NoFirmo::Limite(_))
            ));
            assert_eq!(f.cuantas(nuevo), 0);
        }
        if let Some(nuevo) = nuevo {
            let v = Version {
                huella: Hash48([0x42; 48]),
                tx: Hash48([0x43; 48]),
                tarifa: 7,
            };
            f.reservar_sin_limite(nuevo, v).unwrap();
            esperado_versiones.insert(nuevo, (v.huella, vec![(v.tx, v.tarifa)]));
        }
        drop(f);
        let f = Firmados::abrir(dir, false, sig, false).unwrap();
        assert_eq!(f.mapa, esperado_mapa);
        assert_eq!(f.versiones, esperado_versiones);
        true
    }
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

    fn version(huella: u8, tx: u8, tarifa: u64) -> Version {
        Version {
            huella: Hash48([huella; 48]),
            tx: Hash48([tx; 48]),
            tarifa,
        }
    }

    fn en(altura: u64, limite: u64) -> Ventana {
        Ventana {
            altura,
            bloques: VENTANA_GASTO,
            limite: Some(limite),
        }
    }

    fn es_limite(r: Result<(), NoFirmo>) -> bool {
        matches!(r, Err(NoFirmo::Limite(_)))
    }

    #[test]
    fn limite_de_gasto_en_la_ventana() {
        let d = tmp("limite");
        let mut f = Firmados::abrir(&d, true, 0, false).unwrap();
        f.reservar_version(0, version(1, 1, 400), en(100, 1000))
            .unwrap();
        f.reservar_version(1, version(2, 2, 500), en(100, 1000))
            .unwrap();
        // 400 + 500 + 200 > 1000: no, y no queda anotado.
        assert!(es_limite(f.reservar_version(
            2,
            version(3, 3, 200),
            en(101, 1000)
        )));
        assert_eq!(f.cuantas(2), 0);
        // Un reemplazo del 1 cuenta una vez, con su tarifa mayor: 400 + 600 = 1000, sí.
        f.reservar_version(1, version(2, 4, 600), en(101, 1000))
            .unwrap();
        // 400 + 700 > 1000: no.
        assert!(es_limite(f.reservar_version(
            1,
            version(2, 5, 700),
            en(101, 1000)
        )));
        // Repetir una versión ya firmada no gasta más: sí, aunque esté en el límite.
        f.reservar_version(1, version(2, 4, 600), en(101, 1000))
            .unwrap();
        // El lote 0 sale de la ventana 720 bloques después de firmarlo; el 1, en el 821.
        assert_eq!(f.gasto_en_ventana(819, VENTANA_GASTO, None), 1000);
        assert_eq!(f.gasto_en_ventana(820, VENTANA_GASTO, None), 600);
        assert_eq!(f.gasto_en_ventana(821, VENTANA_GASTO, None), 0);
        f.reservar_version(2, version(3, 3, 400), en(820, 1000))
            .unwrap();
        drop(f);
        // Al reabrir, las alturas siguen ahí: el mismo gasto.
        let mut f = Firmados::abrir(&d, false, 3, false).unwrap();
        assert_eq!(f.gasto_en_ventana(820, VENTANA_GASTO, None), 1000);
        assert!(es_limite(f.reservar_version(
            3,
            version(4, 6, 1),
            en(820, 1000)
        )));
        // Una reorganización que baja la altura deja más lotes dentro, nunca menos.
        assert_eq!(f.gasto_en_ventana(819, VENTANA_GASTO, None), 1400);
        // Más adelante, el 3 entra.
        f.reservar_version(3, version(4, 6, 1), en(821, 1000))
            .unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pasar_de_v_a_w_no_firma_dos_veces_ni_olvida_lo_gastado() {
        // Un registro de la versión anterior: solo líneas `v`, sin altura.
        let d = tmp("v-a-w");
        std::fs::create_dir_all(&d).unwrap();
        let mut t = String::new();
        let mut c = [0; MARCA_BYTES];
        for l in [
            Linea::Version(0, version(1, 1, 300)),
            Linea::Version(1, version(2, 2, 200)),
            Linea::Version(2, version(3, 3, 100)),
            Linea::Version(2, version(3, 4, 150)),
        ] {
            t.push_str(&l.texto(&c));
            c = l.suma(&c);
        }
        std::fs::write(d.join(FIRMADOS), &t).unwrap();
        let mut f = Firmados::abrir(&d, false, 3, false).unwrap();
        // Lo ya gastado no se pone a cero: cuenta entero, a cualquier altura, y se avisa.
        assert_eq!(f.sin_altura(), (3, 650));
        assert_eq!(f.gasto_en_ventana(1_000_000, VENTANA_GASTO, None), 650);
        // Al arrancar se fija la altura del nodo en disco: cuentan hasta 720 bloques después, y
        // un reinicio no la cambia.
        assert_eq!(f.fijar_altura_v(5).unwrap(), 5);
        assert_eq!(
            f.gasto_en_ventana(5 + VENTANA_GASTO - 1, VENTANA_GASTO, None),
            650
        );
        assert_eq!(
            f.gasto_en_ventana(5 + VENTANA_GASTO, VENTANA_GASTO, None),
            0
        );
        let mut g = Firmados::abrir(&d, false, 3, false).unwrap();
        assert_eq!(g.fijar_altura_v(999).unwrap(), 5);
        drop(g);
        std::fs::write(d.join(ALTURA_V), "05\n").unwrap();
        let mut g = Firmados::abrir(&d, false, 3, false).unwrap();
        assert!(g.fijar_altura_v(999).is_err(), "mal formado: no arranca");
        drop(g);
        std::fs::write(d.join(ALTURA_V), "5\n").unwrap();
        // Ninguno de esos números se firma con otro lote, ni el último sin más tarifa; y un lote
        // nuevo que pasaría del límite con lo de antes, tampoco.
        for n in 0..3 {
            assert!(
                f.reservar_version(n, version(9, 9, 999), en(10, u64::MAX))
                    .is_err(),
                "{n}"
            );
        }
        assert!(
            f.reservar_version(2, version(3, 5, 150), en(10, u64::MAX))
                .is_err()
        );
        assert!(es_limite(f.reservar_version(
            3,
            version(4, 6, 51),
            en(10, 700)
        )));
        assert_eq!(f.cuantas(3), 0);
        // Con 50, cabe; desde entonces lo de antes cuenta como firmado a la altura 10.
        f.reservar_version(3, version(4, 6, 50), en(10, 700))
            .unwrap();
        drop(f);
        let f = Firmados::abrir(&d, false, 4, false).unwrap();
        assert_eq!(f.sin_altura(), (0, 0));
        assert_eq!(
            f.gasto_en_ventana(10 + VENTANA_GASTO - 1, VENTANA_GASTO, None),
            700
        );
        assert_eq!(
            f.gasto_en_ventana(10 + VENTANA_GASTO, VENTANA_GASTO, None),
            0
        );
        // Las líneas `v` siguen ahí, sin tocar, y la nueva es `w`.
        let ahora = std::fs::read_to_string(d.join(FIRMADOS)).unwrap();
        assert!(ahora.starts_with(&t), "{ahora}");
        assert!(ahora[t.len()..].starts_with("w 3 "), "{ahora}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn las_versiones_sin_altura_cuentan_hasta_la_siguiente() {
        // Líneas `v` (sin altura) seguidas de una `w`: cuentan como firmadas a la altura de la
        // `w`. Sin ninguna `w` después, cuentan siempre.
        let d = tmp("sin-altura");
        std::fs::create_dir_all(&d).unwrap();
        let mut t = String::new();
        let mut c = [0; MARCA_BYTES];
        for l in [
            Linea::Version(0, version(1, 1, 300)),
            Linea::Firmada(1, version(2, 2, 200), 50),
            Linea::Version(2, version(3, 3, 100)),
        ] {
            t.push_str(&l.texto(&c));
            c = l.suma(&c);
        }
        std::fs::write(d.join(FIRMADOS), &t).unwrap();
        let f = Firmados::abrir(&d, false, 3, false).unwrap();
        assert_eq!(f.gasto_en_ventana(769, VENTANA_GASTO, None), 600);
        assert_eq!(f.gasto_en_ventana(770, VENTANA_GASTO, None), 100);
        assert_eq!(f.gasto_en_ventana(1_000_000, VENTANA_GASTO, None), 100);
        assert_eq!(f.gasto_en_ventana(1_000_000, VENTANA_GASTO, Some(2)), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn firmados_con_versiones_del_mismo_lote() {
        let d = tmp("versiones");
        let mut f = Firmados::abrir(&d, true, 0, false).unwrap();
        f.reservar_sin_limite(0, version(9, 1, 100)).unwrap();
        // La misma versión, otra vez: sí (es idempotente) y no se anota dos veces.
        f.reservar_sin_limite(0, version(9, 1, 100)).unwrap();
        assert_eq!(f.cuantas(0), 1);
        // Otra versión del mismo lote con más tarifa: sí.
        f.reservar_sin_limite(0, version(9, 2, 150)).unwrap();
        // Otra huella (otro lote con el mismo número): no.
        assert!(f.reservar_sin_limite(0, version(8, 3, 900)).is_err());
        // La misma tarifa o menos: no.
        assert!(f.reservar_sin_limite(0, version(9, 3, 150)).is_err());
        assert!(f.reservar_sin_limite(0, version(9, 3, 120)).is_err());
        // Hasta MAX_VERSIONES.
        f.reservar_sin_limite(0, version(9, 3, 200)).unwrap();
        f.reservar_sin_limite(0, version(9, 4, 250)).unwrap();
        assert_eq!(f.cuantas(0), MAX_VERSIONES);
        let e = f.reservar_sin_limite(0, version(9, 5, 300)).err().unwrap();
        assert!(
            matches!(e, NoFirmo::Otro(ref t) if t.contains("no firmo más")),
            "{e:?}"
        );
        // Las anteriores siguen valiendo (por si hay que volver a mandar la firma).
        f.reservar_sin_limite(0, version(9, 1, 100)).unwrap();
        // El formato de antes, para el mismo número: solo una de las ya firmadas.
        f.reservar(0, Hash48([2; 48])).unwrap();
        assert!(f.reservar(0, Hash48([7; 48])).is_err());
        // Con el lote 1 firmado, ya no se firma otra versión del 0.
        f.reservar_sin_limite(1, version(10, 11, 100)).unwrap();
        let e = f.reservar_sin_limite(0, version(9, 6, 50)).err().unwrap();
        assert!(matches!(e, NoFirmo::Otro(_)), "{e:?}");
        // Al reabrir, todo sigue igual.
        let mut f = Firmados::abrir(&d, false, 2, false).unwrap();
        assert_eq!(
            (f.cuantas(0), f.cuantas(1), f.anotados()),
            (MAX_VERSIONES, 1, 2)
        );
        assert!(f.reservar_sin_limite(0, version(9, 6, 999)).is_err());
        assert!(f.reservar_sin_limite(1, version(12, 13, 999)).is_err());
        f.reservar_sin_limite(1, version(10, 13, 101)).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Las líneas `campos`, cada una con su suma encadenada. Una que no se pueda leer lleva una
    /// suma de ceros.
    fn con_sumas(campos: &[String]) -> String {
        let mut c = [0; MARCA_BYTES];
        let mut t = String::new();
        for l in campos {
            match Linea::de_campos(l) {
                Some(x) => {
                    t.push_str(&x.texto(&c));
                    c = x.suma(&c);
                }
                None => t.push_str(&format!("{l} {}\n", "0".repeat(SUMA_HEX))),
            }
        }
        t
    }

    #[test]
    fn un_registro_de_antes_no_admite_reemplazos() {
        let d = tmp("antes");
        let h = hex::encode([1u8; 48]);
        std::fs::write(d.join(FIRMADOS), con_sumas(&[format!("0 {h}")])).unwrap();
        let mut f = Firmados::abrir(&d, false, 1, false).unwrap();
        // La misma transacción: sí. Otra, aunque diga ser del mismo lote: no.
        f.reservar_sin_limite(0, version(9, 1, 100)).unwrap();
        assert!(f.reservar_sin_limite(0, version(9, 2, 500)).is_err());
        assert!(f.reservar_sin_limite(0, version(1, 3, 500)).is_err());
        f.reservar_sin_limite(1, version(9, 4, 100)).unwrap();
        // Y un número dudoso, tampoco.
        let d2 = tmp("antes-dudoso");
        std::fs::create_dir_all(&d2).unwrap();
        let mut g = Firmados::abrir(&d2, false, 3, true).unwrap();
        assert!(g.reservar_sin_limite(3, version(9, 1, 100)).is_err());
        assert!(g.reservar_sin_limite(3, version(0, 0, 100)).is_err());
        for x in [&d, &d2] {
            let _ = std::fs::remove_dir_all(x);
        }
    }

    #[test]
    fn un_registro_con_versiones_mal_formado_no_arranca() {
        let d = tmp("versiones-malas");
        let (a, b, c) = (
            hex::encode([1u8; 48]),
            hex::encode([2u8; 48]),
            hex::encode([3u8; 48]),
        );
        for malo in [
            // Dos huellas para el mismo número.
            format!("v 0 {a} {b} 10\nv 0 {c} {a} 20\n"),
            // La misma versión dos veces.
            format!("v 0 {a} {b} 10\nv 0 {a} {b} 20\n"),
            // Con y sin versiones.
            format!("0 {b}\nv 0 {a} {c} 20\n"),
            format!("v 0 {a} {c} 20\n0 {b}\n"),
            // Campos de menos, de más o mal escritos.
            format!("v 0 {a} {b}\n"),
            format!("v 0 {a} {b} 10 1\n"),
            format!("v 0 {a} zz 10\n"),
            format!("v x {a} {b} 10\n"),
            format!("v 0 {a} {b} -1\n"),
            // Más versiones que el tope.
            (0..=MAX_VERSIONES)
                .map(|i| format!("v 0 {a} {} {i}\n", hex::encode([10 + i as u8; 48])))
                .collect(),
        ] {
            // Con sumas que cuadran: lo que falla es el contenido.
            let campos: Vec<String> = malo.lines().map(str::to_string).collect();
            let t = con_sumas(&campos);
            std::fs::write(d.join(FIRMADOS), &t).unwrap();
            assert!(Firmados::abrir(&d, false, 1, false).is_err(), "{t}");
        }
        // Una versión cortada al final es una firma que no se llegó a dar: se descarta.
        let mut t = con_sumas(&[format!("v 0 {a} {b} 10")]);
        t.push_str(&format!("v 0 {a} {c}"));
        std::fs::write(d.join(FIRMADOS), t).unwrap();
        let mut f = Firmados::abrir(&d, false, 1, false).unwrap();
        assert_eq!(f.cuantas(0), 1);
        f.reservar_sin_limite(0, version(1, 3, 11)).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn una_version_a_medias_se_deshace() {
        let d = tmp("version-a-medias");
        let mut f = Firmados::abrir(&d, true, 0, false).unwrap();
        f.reservar_sin_limite(0, version(9, 1, 100)).unwrap();
        let r = f.reservar_version_con(0, version(9, 2, 200), SIN_LIMITE, |a, b| {
            a.write_all(&b[..b.len() / 2])?;
            Err(std::io::Error::other("disco lleno"))
        });
        assert!(matches!(r, Err(NoFirmo::Disco(_))));
        assert!(!f.roto);
        assert_eq!(f.cuantas(0), 1);
        f.reservar_sin_limite(0, version(9, 2, 200)).unwrap();
        let f = Firmados::abrir(&d, false, 1, false).unwrap();
        assert_eq!(f.cuantas(0), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Un registro dañado nunca deja firmar otro lote con un número ya firmado. Cambiar cualquier
    /// byte de un registro válido (con una línea dudosa, firmas simples y versiones) a cualquier
    /// otro valor, también en la última línea y en su salto, o no deja arrancar o deja todos los
    /// números protegidos: ni otra transacción ni otra versión. Quitar una línea del medio no
    /// deja arrancar. (Que falte la última línea entera no se puede distinguir de una firma que
    /// nunca se dio; por eso se anota y se sincroniza antes de firmar.)
    #[test]
    fn un_registro_danado_nunca_deja_firmar_dos_veces() {
        let d = tmp("danado");
        let mut f = Firmados::abrir(&d, false, 6, true).unwrap();
        f.reservar(7, Hash48([1; 48])).unwrap();
        f.reservar_sin_limite(8, version(9, 2, 100)).unwrap();
        f.reservar_sin_limite(8, version(9, 3, 150)).unwrap();
        f.reservar_sin_limite(9, version(10, 4, 100)).unwrap();
        let numeros = [6u64, 7, 8, 9];
        let bueno = std::fs::read(d.join(FIRMADOS)).unwrap();
        let protegido = |b: &[u8]| -> bool {
            std::fs::write(d.join(FIRMADOS), b).unwrap();
            let Ok(mut f) = Firmados::abrir(&d, false, 9, false) else {
                return true;
            };
            numeros.iter().all(|n| {
                f.reservar(*n, Hash48([0xee; 48])).is_err()
                    && f.reservar_sin_limite(*n, version(0xdd, 0xee, u64::MAX))
                        .is_err()
            })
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
        let sin_medio: Vec<u8> = lineas
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 2)
            .flat_map(|(_, l)| l.iter().copied())
            .collect();
        std::fs::write(d.join(FIRMADOS), &sin_medio).unwrap();
        assert!(Firmados::abrir(&d, false, 9, false).is_err());
        // Una escritura cortada de la línea siguiente se descarta, y lo anterior sigue protegido.
        for cola in [&b"10 abc"[..], b"v 10 ab", b"v"] {
            let mut cortada = bueno.clone();
            cortada.extend_from_slice(cola);
            assert!(protegido(&cortada));
            std::fs::write(d.join(FIRMADOS), &cortada).unwrap();
            Firmados::abrir(&d, false, 10, false).unwrap();
            assert_eq!(std::fs::read(d.join(FIRMADOS)).unwrap(), bueno);
        }
        // La última línea entera sin su salto se da por anotada.
        std::fs::write(d.join(FIRMADOS), &bueno[..bueno.len() - 1]).unwrap();
        let mut f = Firmados::abrir(&d, false, 10, false).unwrap();
        assert!(f.reservar_sin_limite(9, version(10, 5, 999)).is_ok());
        assert!(f.reservar_sin_limite(9, version(11, 6, 9999)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Las líneas del formato anterior, sin suma (simples o versiones), no se aceptan: el
    /// miembro no arranca hasta que el operador las convierte con `--migrar-firmados`, que
    /// guarda el original.
    #[test]
    fn el_formato_anterior_no_arranca_hasta_migrarlo() {
        let d = tmp("anterior");
        let (a, b) = (hex::encode([5u8; 48]), hex::encode([6u8; 48]));
        let viejo = format!("3 {a}\nv 4 {a} {b} 10\nv 4 {a} {a} 20\n");
        std::fs::write(d.join(FIRMADOS), &viejo).unwrap();
        let e = Firmados::abrir(&d, false, 5, false)
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("--migrar-firmados"), "{e}");
        // Mezclado con líneas con suma, tampoco, y la migración no lo toca.
        let d2 = tmp("anterior-mezcla");
        let mut t = con_sumas(&[format!("0 {a}")]);
        t.push_str(&format!("1 {b}\n"));
        std::fs::write(d2.join(FIRMADOS), &t).unwrap();
        assert!(Firmados::abrir(&d2, false, 2, false).is_err());
        assert!(migrar_firmados(&d2).is_err());
        assert_eq!(std::fs::read_to_string(d2.join(FIRMADOS)).unwrap(), t);
        // Uno del formato anterior pero con un número repetido no se migra.
        let d3 = tmp("anterior-repetido");
        std::fs::write(d3.join(FIRMADOS), format!("3 {a}\n3 {b}\n")).unwrap();
        assert!(migrar_firmados(&d3).is_err());
        assert!(!d3.join(format!("{FIRMADOS}.sin-suma")).exists());
        // Ni uno sin el salto final, ni uno no canónico; no queda ningún archivo a medias.
        for malo in [
            format!("3 {a}"),
            format!("03 {a}\n"),
            format!("v 4 {a} {b} 010\n"),
        ] {
            let e = tmp("anterior-malo");
            std::fs::write(e.join(FIRMADOS), &malo).unwrap();
            assert!(migrar_firmados(&e).is_err(), "{malo:?}");
            assert_eq!(std::fs::read_to_string(e.join(FIRMADOS)).unwrap(), malo);
            assert!(!e.join(format!("{FIRMADOS}.sin-suma")).exists());
            assert!(!e.join(format!("{FIRMADOS}.nuevo")).exists());
            let _ = std::fs::remove_dir_all(&e);
        }
        // Y convierte uno bueno, guardando el original.
        assert_eq!(migrar_firmados(&d).unwrap(), 3);
        assert_eq!(
            std::fs::read_to_string(d.join(format!("{FIRMADOS}.sin-suma"))).unwrap(),
            viejo
        );
        let mut f = Firmados::abrir(&d, false, 5, false).unwrap();
        assert!(f.reservar(3, Hash48([7; 48])).is_err());
        assert_eq!(f.cuantas(4), 2);
        assert!(f.reservar_sin_limite(4, version(5, 7, 15)).is_err());
        f.reservar_sin_limite(4, version(5, 7, 25)).unwrap();
        // Una segunda migración no se hace.
        assert!(migrar_firmados(&d).is_err());
        for x in [&d, &d2, &d3] {
            let _ = std::fs::remove_dir_all(x);
        }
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
