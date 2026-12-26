//! Servicio local de la L2 federada (`docs/l2/servicio.md`), **solo regtest**.
//!
//! Recibe transferencias y retiros de la L2 y registra depósitos. Arma lotes con el puente de
//! `quantic-l2-federada`: barre depósitos, acredita los que ya tienen su barrido firme, aplica
//! las transacciones, firma la transacción de lote con las llaves de PRUEBA de la federación y la
//! publica, con la raíz del lote en la extensión `0x0002`. Guarda todo en disco antes de
//! publicar, y al arrancar reconstruye el estado desde los lotes guardados.
//!
//! Se niega a arrancar en testnet y en mainnet, y su API solo escucha en loopback, con topes de
//! tamaño, de peticiones por IP y de peticiones a la vez.
#![forbid(unsafe_code)]

pub mod autenticacion;
pub mod disco;
pub mod espejo;
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzz;
pub mod miembro;
pub mod pendientes;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, ensure};
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path as Ruta, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use quantic_cli::{cartera::Cartera, rpc::Rpc, secreto};
use quantic_consensus::{ChainParams, Network};
use quantic_crypto::{hybrid, mldsa, schnorr};
use quantic_l2_federada::{
    LoteError, MAX_REORG, codigo,
    puente::{
        Deposito, Hechos, Parametros, Publicacion, Puente, PuenteError, huella_lote, minimo_retiro,
    },
    tx::{Firmada, Tx},
};
use quantic_primitives::{Amount, Decodable, Encodable, Hash48, OutPoint, Transaction, TxOut};
use quantic_script::leaf::policy_key_hash;
use quantic_web::{Error, Servidor, ServidorToml, Visitantes, cabeceras};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use crate::{
    disco::Disco,
    pendientes::{Pendientes, Rechazo},
};

/// Peticiones por minuto y por IP si la configuración no dice otra cosa.
const PETICIONES: u32 = 120;
/// Tope del cuerpo de una petición: una transacción firmada en hexadecimal ocupa unos 15 KB.
pub const MAX_CUERPO: usize = 32 * 1024;
/// Transacciones pendientes como mucho; más, se rechazan hasta el próximo lote.
pub const MAX_PENDIENTES: usize = 1_000;
/// Depósitos registrados sin barrer como mucho.
pub const MAX_DEPOSITOS: usize = 100;
/// Depósitos que barre un lote como mucho: cada uno suma unos 20 000 vB.
pub const MAX_BARRIDOS_POR_LOTE: usize = 3;
/// Cada cuántos segundos se mira si cambió la punta de la cadena.
const PUNTA_CADA_S: u64 = 2;
/// Al arrancar, cada cuántos lotes leídos se mira si el último ya es firme, para olvidarlo
/// con los anteriores: así no quedan todos en memoria a la vez.
const OLVIDAR_CADA: usize = 64;
/// Peticiones atendidas a la vez; las demás reciben 503.
const A_LA_VEZ: usize = 8;
/// Tiempo máximo de una petición.
const TIEMPO_MAX: Duration = Duration::from_secs(60);
/// CSP de las respuestas: el servicio solo devuelve JSON.
pub const CSP: &str = "default-src 'none'; frame-ancestors 'none'";
/// Métodos RPC que usa el servicio: su usuario de `rpcauth` necesita exactamente estos.
pub const METODOS: &[&str] = &[
    "getblockchaininfo",
    "getmempoolinfo",
    "getrawtransaction",
    "gettxout",
    "sendrawtransaction",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toml {
    servidor: ServidorToml,
    l2: L2Toml,
}

fn c_dep() -> u32 {
    quantic_l2_federada::CONFIRMACIONES_DEPOSITO
}

/// Tope absoluto, en quanta/vB, hasta el que un miembro firma aunque pase del doble de su mínima
/// ([`tasa_maxima`]), si su configuración no dice otro. Tiene que ser el mismo en todos los
/// miembros (`docs/l2/federada.md` § 12). El coordinador no lo usa.
pub const TASA_TOPE_POR_DEFECTO: u64 = 64;

fn tasa_tope() -> u64 {
    TASA_TOPE_POR_DEFECTO
}

/// La tasa más alta que firma un miembro cuyo nodo tiene la mínima `minima`: el doble de su
/// mínima o el tope absoluto `tope`, lo que sea mayor. Nunca firma menos que su mínima.
pub fn tasa_maxima(minima: u64, tope: u64) -> u64 {
    minima.saturating_mul(miembro::TASA_MAXIMA_FACTOR).max(tope)
}

/// Respuestas de los miembros a `/tasa` que el coordinador espera, como mucho.
pub const TIEMPO_TASA: std::time::Duration = std::time::Duration::from_secs(5);

/// La tasa de un lote (`docs/l2/federada.md` § 12): la mayor entre la mínima del nodo propio y
/// la `k`-ésima más baja de las mínimas que dieron los miembros. Así al menos `k` miembros
/// tienen una mínima que no pasa de ella, y nadie más tiene que bajar de la suya. `None` si
/// respondieron menos de `k`.
pub fn tasa_del_lote(propia: u64, mut de_miembros: Vec<u64>, k: usize) -> Option<u64> {
    if k == 0 || de_miembros.len() < k {
        return None;
    }
    de_miembros.sort_unstable();
    Some(propia.max(de_miembros[k - 1]))
}

/// Sección `[l2]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct L2Toml {
    datos: PathBuf,
    federacion_llaves: PathBuf,
    /// Semillas de `k` firmantes en esta misma máquina (el modo de siempre). No va con
    /// `miembros`.
    #[serde(default)]
    firmantes_archivo: Option<PathBuf>,
    /// Miembros separados, cada uno en su proceso con su llave: el servicio solo junta sus
    /// firmas y no tiene llaves. No va con `firmantes_archivo`.
    #[serde(default)]
    miembros: Vec<MiembroRemotoToml>,
    consejo_llaves: PathBuf,
    k: u8,
    k_consejo: u8,
    t_r: u32,
    t_d: u32,
    #[serde(default = "c_dep")]
    c_dep: u32,
    cuenta_tarifas: String,
    puente_inicial: String,
    #[serde(default)]
    intervalo_lote_s: u64,
    /// Lotes nuevos como mucho por cada punta de la cadena (un bloque nuevo o una
    /// reorganización); 0, sin límite. Los reemplazos por tarifa no cuentan
    /// (`docs/l2/federada.md` § 13).
    #[serde(default = "lotes_por_bloque")]
    lotes_por_bloque: u64,
}

fn lotes_por_bloque() -> u64 {
    LOTES_POR_BLOQUE
}

/// Lotes nuevos por bloque por defecto: uno. Mientras espera, las transacciones se acumulan para
/// el siguiente.
pub const LOTES_POR_BLOQUE: u64 = 1;

/// Un miembro separado en `[[l2.miembros]]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MiembroRemotoToml {
    /// `http://127.0.0.1:<puerto>` (solo loopback).
    url: String,
    /// Índice de su llave en `federacion_llaves`, desde 0.
    indice: usize,
    /// Archivo privado con la clave que comparte con ese miembro.
    clave_archivo: PathBuf,
}

/// Tope de la respuesta de un miembro: una firma parcial por entrada, en hexadecimal.
const MAX_RESPUESTA_MIEMBRO: usize = 16 * 1024 * 1024;
/// Cuánto se espera la respuesta de un miembro.
const ESPERA_MIEMBRO: Duration = Duration::from_secs(20);

/// Configuración comprobada (sin leer todavía los archivos de llaves).
pub struct Config {
    /// La sección `[servidor]`.
    pub servidor: Servidor,
    l2: L2Toml,
}

/// `txid:vout`.
pub fn outpoint(s: &str) -> Option<OutPoint> {
    let (t, v) = s.split_once(':')?;
    if t.len() != 96 {
        return None;
    }
    let txid = Hash48::from_slice(&hex::decode(t).ok()?)?;
    let vout = v.parse().ok()?;
    Some(OutPoint { txid, vout })
}

fn texto(o: &OutPoint) -> String {
    format!("{}:{}", hex::encode(o.txid.0), o.vout)
}

fn h48(s: &str) -> Option<Hash48> {
    if s.len() != 96 {
        return None;
    }
    Hash48::from_slice(&hex::decode(s).ok()?)
}

impl Config {
    /// Lee y comprueba el archivo.
    pub fn leer(ruta: &Path) -> anyhow::Result<Self> {
        let t = std::fs::read_to_string(ruta).with_context(|| format!("{}", ruta.display()))?;
        Self::de_texto(&t)
    }

    /// Comprueba la configuración: solo regtest y solo loopback.
    pub fn de_texto(texto: &str) -> anyhow::Result<Self> {
        let t: Toml = toml::from_str(texto)?;
        let servidor = t.servidor.comprobar("el servicio de la L2", PETICIONES)?;
        ensure!(
            servidor.params.network == Network::Regtest,
            "el servicio de la L2 solo funciona en regtest: no arranca en {}",
            servidor.params.network.name()
        );
        ensure!(
            servidor.escuchar.ip().is_loopback(),
            "el servicio de la L2 solo escucha en loopback (127.0.0.1 o ::1), no en {}",
            servidor.escuchar
        );
        ensure!(
            outpoint(&t.l2.puente_inicial).is_some(),
            "puente_inicial: tiene que ser txid:vout"
        );
        ensure!(
            h48(&t.l2.cuenta_tarifas).is_some(),
            "cuenta_tarifas: 96 caracteres hexadecimales"
        );
        ensure!(
            t.l2.firmantes_archivo.is_some() != !t.l2.miembros.is_empty(),
            "[l2]: hace falta firmantes_archivo o [[l2.miembros]], y no los dos"
        );
        let mut indices = Vec::new();
        for m in &t.l2.miembros {
            ensure!(
                m.url.starts_with("http://127.0.0.1:") || m.url.starts_with("http://[::1]:"),
                "[[l2.miembros]]: {} no es loopback (http://127.0.0.1:<puerto>)",
                m.url
            );
            ensure!(
                !indices.contains(&m.indice),
                "[[l2.miembros]]: el índice {} está repetido",
                m.indice
            );
            indices.push(m.indice);
        }
        ensure!(
            t.l2.miembros.is_empty() || t.l2.miembros.len() >= usize::from(t.l2.k),
            "[[l2.miembros]]: hacen falta al menos k = {} miembros",
            t.l2.k
        );
        Ok(Self { servidor, l2: t.l2 })
    }
}

/// Llaves públicas híbridas, una por línea en hexadecimal (32 + 2592 bytes).
fn leer_llaves(ruta: &Path) -> anyhow::Result<Vec<hybrid::PublicKey>> {
    let t = std::fs::read_to_string(ruta).with_context(|| format!("{}", ruta.display()))?;
    t.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let b = hex::decode(l)
                .ok()
                .filter(|b| b.len() == codigo::BYTES_LLAVE);
            let b = b.ok_or_else(|| anyhow::anyhow!("{}: llave mal formada", ruta.display()))?;
            let mut s = [0u8; schnorr::PK_LEN];
            s.copy_from_slice(&b[..schnorr::PK_LEN]);
            Ok(hybrid::PublicKey {
                schnorr: s,
                mldsa: b[schnorr::PK_LEN..].to_vec(),
            })
        })
        .collect()
}

/// Llave de PRUEBA a partir de una semilla de 32 bytes. Solo regtest: no es una derivación
/// para fondos reales.
pub fn llave_de_prueba(semilla: &[u8; 32]) -> anyhow::Result<hybrid::SecretKey> {
    Ok(hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(semilla)
            .map_err(|_| anyhow::anyhow!("semilla inválida para Schnorr"))?,
        mldsa: mldsa::SecretKey::from_seed(semilla),
    })
}

/// Semillas de los firmantes (archivo privado 0600), una por línea en hexadecimal.
fn leer_firmantes(ruta: &Path) -> anyhow::Result<Vec<hybrid::SecretKey>> {
    let t = secreto::leer_archivo_privado(ruta)?;
    t.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let b: [u8; 32] = hex::decode(l)
                .ok()
                .and_then(|b| b.try_into().ok())
                .ok_or_else(|| anyhow::anyhow!("{}: semilla mal formada", ruta.display()))?;
            llave_de_prueba(&b)
        })
        .collect()
}

fn bloquear<F: Future>(f: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(f))
}

fn hx(h: &Hash48) -> Value {
    json!(hex::encode(h.0))
}

/// La cadena según el nodo, por RPC.
pub struct PorRpc<'a>(pub &'a Rpc);

impl Hechos for PorRpc<'_> {
    fn confirmaciones(&self, txid: &Hash48) -> Option<u32> {
        let v = bloquear(
            self.0
                .call("getrawtransaction", vec![hx(txid), json!(true)]),
        )
        .ok()?;
        v["confirmations"]
            .as_u64()
            .filter(|c| *c > 0)
            .and_then(|c| u32::try_from(c).ok())
    }

    fn sin_gastar(&self, o: &OutPoint) -> Option<(TxOut, u32)> {
        let v = bloquear(self.0.call("gettxout", vec![hx(&o.txid), json!(o.vout)])).ok()?;
        let c = h48(v["commitment"].as_str()?)?;
        let confs = u32::try_from(v["confirmations"].as_u64()?).ok()?;
        Some((TxOut::pay(Amount(v["value"].as_u64()?), c), confs))
    }

    fn salida(&self, o: &OutPoint) -> Option<TxOut> {
        let v = bloquear(
            self.0
                .call("getrawtransaction", vec![hx(&o.txid), json!(false)]),
        )
        .ok()?;
        let tx = Transaction::from_bytes(&hex::decode(v.as_str()?).ok()?).ok()?;
        tx.outputs.get(usize::try_from(o.vout).ok()?).cloned()
    }
}

/// Quién firma los lotes.
enum Firmas {
    /// `k` llaves en esta misma máquina.
    Locales(Vec<hybrid::SecretKey>),
    /// Miembros separados: el servicio no tiene llaves.
    Remotas(Vec<Remoto>),
}

/// Un miembro separado.
#[derive(Clone)]
struct Remoto {
    url: String,
    indice: usize,
    clave: Vec<u8>,
    pk: hybrid::PublicKey,
}

/// Lo que cambia con cada petición o lote.
/// Solo en compilaciones de depuración, para las pruebas: si `QUANTIC_L2_PRUEBA_PARAR` vale
/// `etapa`, lo anota y se queda parado para que la prueba lo mate con SIGKILL justo ahí. En una
/// compilación de producción no hace nada.
pub(crate) fn punto_de_prueba(etapa: &str) {
    #[cfg(debug_assertions)]
    if std::env::var("QUANTIC_L2_PRUEBA_PARAR").is_ok_and(|v| v == etapa) {
        eprintln!("parado en {etapa}");
        loop {
            std::thread::sleep(Duration::from_secs(3600));
        }
    }
    let _ = etapa;
}

/// Versiones del último lote reemplazado por tarifa (`versiones.json`, `docs/l2/federada.md`
/// § 11, salida D). Se borra cuando la versión de la cadena es firme.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Versiones {
    /// Número del lote.
    lote: u64,
    /// Cuántas versiones se pidieron firmar, publicadas o no.
    cuantas: usize,
    /// Las transacciones completas (con testigos) de las versiones publicadas, en hexadecimal:
    /// cualquiera puede confirmarse.
    publicadas: Vec<String>,
}

impl Versiones {
    fn txs(&self) -> Vec<Transaction> {
        self.publicadas
            .iter()
            .filter_map(|h| Transaction::from_bytes(&hex::decode(h).ok()?).ok())
            .collect()
    }
}

struct Interno {
    puente: Puente,
    /// El puente antes del último lote: para reemplazarlo o seguir otra versión. `None` sin
    /// lotes.
    anterior: Option<Puente>,
    /// Versiones del último lote reemplazado, mientras no sea firme.
    versiones: Option<Versiones>,
    /// Los lotes publicados que todavía se pueden deshacer, para volver a mandarlos (ver
    /// [`Servicio::republicar`]). Los firmes salen: siguen en disco y en el estado.
    publicadas: Vec<Publicacion>,
    /// Las pendientes y el estado con ellas aplicadas (ver [`pendientes`]).
    pendientes: Pendientes,
    depositos: Vec<Deposito>,
    /// La punta de la cadena con la que se recalcularon las pendientes por última vez.
    punta: Option<String>,
    /// La punta en la que se armó el último lote nuevo y el número del primer lote armado en
    /// ella: para no pasar de `lotes_por_bloque` lotes nuevos por punta.
    ritmo: Option<(String, u64)>,
}

/// El servicio.
pub struct Servicio {
    rpc: Rpc,
    disco: Disco,
    firmas: Firmas,
    http: reqwest::Client,
    /// Firmas que hacen falta (`k`).
    k: usize,
    /// Ver [`LOTES_POR_BLOQUE`]; 0, sin límite.
    lotes_por_bloque: u64,
    interno: Mutex<Interno>,
    visitantes: Visitantes,
    turnos: Semaphore,
}

impl Servicio {
    fn hechos(&self) -> PorRpc<'_> {
        PorRpc(&self.rpc)
    }

    /// La tasa mínima del nodo propio. La usan las comprobaciones de admisión (el mínimo de un
    /// retiro y si un depósito se puede barrer), que no dependen de que respondan los miembros,
    /// igual que antes de § 12. El lote vuelve a comprobar todo con su propia tasa.
    async fn tasa_propia(&self) -> anyhow::Result<u64> {
        Cartera::tasa_minima(&self.rpc).await
    }

    /// La tasa de un lote nuevo o de un reemplazo. Con llaves locales, la mínima del nodo. Con
    /// miembros separados, [`tasa_del_lote`] con las mínimas que dan los miembros por `/tasa`
    /// (`docs/l2/federada.md` § 12): cada uno tiene [`TIEMPO_TASA`] para responder, y una
    /// respuesta que no llega a tiempo, mal formada, sin autenticar o de 0 se descarta. Una
    /// mínima alta no se descarta: hasta `n − k` mentirosos no mueven la `k`-ésima más baja, y
    /// descartarlas pararía la L2 cuando las tarifas suben en toda la red. Si quedan menos de
    /// `k`, no se propone nada.
    async fn tasa(&self) -> anyhow::Result<u64> {
        let propia = self.tasa_propia().await?;
        let Firmas::Remotas(remotos) = &self.firmas else {
            return Ok(propia);
        };
        let mut set = tokio::task::JoinSet::new();
        for r in remotos.iter().cloned() {
            let http = self.http.clone();
            set.spawn(async move {
                let r2 = r.clone();
                let v = tokio::time::timeout(TIEMPO_TASA, pedir_miembro(&http, &r2, "/tasa", b""))
                    .await;
                (r.indice, v)
            });
        }
        let mut minimas = Vec::new();
        while let Some(hecho) = set.join_next().await {
            let Ok((quien, v)) = hecho else { continue };
            match v {
                Ok(Ok((200, v))) => match v["tasa_minima"].as_u64() {
                    Some(t) if t > 0 => minimas.push(t),
                    Some(_) => eprintln!("miembro {quien}: tasa mínima 0: se descarta"),
                    None => {
                        eprintln!("miembro {quien}: respuesta a /tasa mal formada: se descarta")
                    }
                },
                Ok(Ok((c, v))) => eprintln!("miembro {quien}: /tasa respondió {c} {v}"),
                Ok(Err(e)) => eprintln!("miembro {quien}: /tasa: {e:#}"),
                Err(_) => eprintln!(
                    "miembro {quien}: /tasa no respondió en {} s",
                    TIEMPO_TASA.as_secs()
                ),
            }
        }
        let n = minimas.len();
        let tasa = tasa_del_lote(propia, minimas, self.k).with_context(|| {
            format!(
                "solo {n} de {} miembros dieron una tasa mínima válida y hacen falta {}: no se \
                 propone ningún lote",
                remotos.len(),
                self.k
            )
        })?;
        eprintln!("tasa del lote: {tasa} (la de mi nodo, {propia}; {n} miembros respondieron)");
        Ok(tasa)
    }

    /// Manda al nodo las transacciones de lote que no están en un bloque ni en la mempool (por
    /// un corte justo después de guardarlas, o por una reorganización).
    ///
    /// Antes olvida los lotes firmes: con más de `MAX_REORG` confirmaciones ninguna
    /// reorganización los saca de la cadena. Cada lote gasta la salida puente del anterior, así
    /// que si uno está firme, los anteriores también: basta buscar desde el final. Sin esto, la
    /// memoria y las consultas al nodo de cada vuelta crecían con toda la historia de la L2.
    async fn republicar(&self, i: &mut Interno) {
        let h = self.hechos();
        self.seguir_version(i, &h).await;
        let firme = i.publicadas.iter().rposition(|p| {
            h.confirmaciones(&quantic_crypto::ids::txid(&p.tx))
                .is_some_and(|c| c > MAX_REORG)
        });
        if let Some(k) = firme {
            i.publicadas.drain(..=k);
        }
        for p in &i.publicadas {
            let txid = quantic_crypto::ids::txid(&p.tx);
            if h.confirmaciones(&txid).is_some() {
                continue;
            }
            let en_mempool = self
                .rpc
                .call("getrawtransaction", vec![hx(&txid), json!(true)])
                .await
                .is_ok_and(|v| v["in_mempool"] == json!(true));
            if en_mempool {
                continue;
            }
            match self
                .rpc
                .call(
                    "sendrawtransaction",
                    vec![json!(hex::encode(p.tx.to_bytes()))],
                )
                .await
            {
                Ok(_) => eprintln!("lote {} vuelto a publicar", p.lote.encabezado.numero),
                Err(e) => eprintln!(
                    "no se pudo volver a publicar el lote {}: {e}",
                    p.lote.encabezado.numero
                ),
            }
        }
    }

    /// Con varias versiones del último lote: si se confirmó otra que la que se sigue, se pasa a
    /// esa (se rehace el puente desde el de antes del lote y se avisa a los miembros). Cuando
    /// la de la cadena es firme, se olvidan las versiones.
    async fn seguir_version(&self, i: &mut Interno, h: &PorRpc<'_>) {
        let Some(v) = i.versiones.clone() else {
            return;
        };
        let txs = v.txs();
        if txs.iter().any(|t| {
            h.confirmaciones(&quantic_crypto::ids::txid(t))
                .is_some_and(|c| c > MAX_REORG)
        }) {
            match self.disco.borrar_versiones() {
                Ok(()) => {
                    eprintln!("lote {}: la versión de la cadena es firme", v.lote);
                    i.versiones = None;
                }
                Err(e) => eprintln!("no se pudieron borrar las versiones: {e:#}"),
            }
            return;
        }
        let Some(ultima) = i.publicadas.last().cloned() else {
            return;
        };
        if ultima.lote.encabezado.numero != v.lote
            || h.confirmaciones(&quantic_crypto::ids::txid(&ultima.tx))
                .is_some()
        {
            return;
        }
        let Some(otra) = txs
            .into_iter()
            .find(|t| *t != ultima.tx && h.confirmaciones(&quantic_crypto::ids::txid(t)).is_some())
        else {
            return;
        };
        let p = Publicacion {
            lote: ultima.lote.clone(),
            barridos: ultima.barridos.clone(),
            tx: otra,
        };
        let Some(mut nuevo) = i.anterior.clone() else {
            return;
        };
        if let Err(e) = nuevo.reaplicar(&p, h) {
            eprintln!("lote {}: la versión confirmada no vale: {e}", v.lote);
            return;
        }
        if let Err(e) = self.disco.reemplazar_lote(v.lote, &p) {
            eprintln!(
                "lote {}: no se pudo guardar la versión confirmada: {e:#}",
                v.lote
            );
            return;
        }
        eprintln!(
            "lote {}: se confirmó otra versión, {}; se sigue esa",
            v.lote,
            hex::encode(quantic_crypto::ids::txid(&p.tx).0)
        );
        i.puente = nuevo;
        let aviso = Arc::new(hex::encode(codigo::publicacion_a_bytes(&p)));
        if let Some(u) = i.publicadas.last_mut() {
            *u = p;
        }
        self.avisar(aviso);
    }

    /// Manda a cada miembro, en segundo plano, una publicación (`/publicado`).
    fn avisar(&self, aviso: Arc<String>) {
        if let Firmas::Remotas(remotos) = &self.firmas {
            for r in remotos.iter().cloned() {
                let (b, http) = (aviso.clone(), self.http.clone());
                tokio::spawn(async move {
                    if let Err(e) = pedir_miembro(&http, &r, "/publicado", b.as_bytes()).await {
                        eprintln!("miembro {}: no recibió el lote: {e:#}", r.indice);
                    }
                });
            }
        }
    }

    /// ¿Está `txid` en la mempool del nodo?
    async fn en_mempool(&self, txid: &Hash48) -> bool {
        self.rpc
            .call("getrawtransaction", vec![hx(txid), json!(true)])
            .await
            .is_ok_and(|v| v["in_mempool"] == json!(true))
    }

    /// Recalcula desde cero el estado con las pendientes, sobre el del último lote. Las que ya
    /// no valen se descartan.
    fn depurar(i: &mut Interno) {
        let fuera = i.pendientes.rehacer(i.puente.estado());
        if fuera > 0 {
            eprintln!("{fuera} transacciones pendientes descartadas: ya no valen");
        }
    }

    /// Si cambió la punta de la cadena (un bloque nuevo o una reorganización), recalcula las
    /// pendientes. Hoy no dependen de la cadena (no acreditan depósitos), así que el resultado
    /// tiene que ser el mismo; se recalcula igual, para no confiar en eso.
    async fn vigilar_punta(&self) {
        let Ok(info) = self.rpc.call("getblockchaininfo", vec![]).await else {
            return;
        };
        let Some(punta) = info["bestblockhash"].as_str().map(str::to_string) else {
            return;
        };
        let mut i = self.interno.lock().await;
        if i.punta.as_deref() == Some(&punta) {
            return;
        }
        if i.punta.is_some() {
            Self::depurar(&mut i);
            eprintln!(
                "punta nueva {punta} (altura {}): pendientes recalculadas ({})",
                info["blocks"],
                i.pendientes.len()
            );
        }
        i.punta = Some(punta);
    }

    /// Arma, firma, guarda y publica un lote si hay algo que hacer. Devuelve su número y txid.
    async fn armar_lote(&self, i: &mut Interno) -> anyhow::Result<Option<(u64, Hash48)>> {
        // Con miembros separados, si un lote quedó propuesto y sin publicar, se vuelve a pedir
        // el mismo: un miembro que ya lo firmó no firma otro con ese número.
        if let Firmas::Remotas(_) = &self.firmas {
            // Primero, la versión del último lote que está en la cadena, y si ya es firme (con
            // `intervalo_lote_s` no hay otra vuelta que lo mire).
            if i.versiones.is_some() {
                let h = self.hechos();
                self.seguir_version(i, &h).await;
            }
            let sig = i.puente.ultimo().map_or(0, |e| e.numero + 1);
            if let Some(b) = self.disco.propuesta()? {
                let p: miembro::PideFirma =
                    serde_json::from_slice(&b).context("propuesta guardada mal formada")?;
                if p.lote == sig {
                    // Si la tasa mínima subió por encima de la suya, se pide otra versión del
                    // mismo lote con la de ahora (`docs/l2/federada.md` § 11, salida D).
                    let tasa = self.tasa().await?;
                    if p.tasa < tasa {
                        return self.reemplazar(i, p, tasa, false).await.map(Some);
                    }
                    return self.armar_propuesto(i, p, false).await.map(Some);
                }
                // Otra versión del último lote publicado, pedida antes de un corte. Si alguna
                // versión de ese lote ya está en un bloque (`seguir_version` la acaba de
                // adoptar), la propuesta sobra: se borra sin pedir firmas.
                let en_cadena = i.publicadas.last().is_some_and(|u| {
                    self.hechos()
                        .confirmaciones(&quantic_crypto::ids::txid(&u.tx))
                        .is_some()
                });
                if p.lote + 1 == sig && !en_cadena {
                    return self.armar_propuesto(i, p, true).await.map(Some);
                }
                if p.lote + 1 == sig {
                    eprintln!(
                        "lote {}: ya hay una versión en un bloque; se borra la propuesta de otra",
                        p.lote
                    );
                }
                self.disco.borrar_propuesta()?;
            }
            // Después de un lote con varias versiones, el siguiente espera a que la de la
            // cadena sea firme: si no, una reorganización que confirme otra lo dejaría sin valor.
            if i.versiones.as_ref().is_some_and(|v| v.lote + 1 == sig) {
                return Ok(None);
            }
            // El último lote publicado no está en un bloque ni en la mempool: no se arma otro
            // encima. Si su tasa quedó por debajo de la mínima, se pide otra versión.
            if let Some(u) = i.publicadas.last().cloned() {
                let txid = quantic_crypto::ids::txid(&u.tx);
                if self.hechos().confirmaciones(&txid).is_none() && !self.en_mempool(&txid).await {
                    let tasa = self.tasa().await?;
                    match Self::tasa_pagada(i, &u) {
                        Some(pagada) if pagada < tasa => {
                            let mut sin = u.tx.clone();
                            for e in &mut sin.inputs {
                                e.witness = Default::default();
                            }
                            let p = miembro::PideFirma {
                                lote: u.lote.encabezado.numero,
                                tasa: pagada,
                                txs: u
                                    .lote
                                    .txs
                                    .iter()
                                    .map(|t| hex::encode(codigo::firmada_a_bytes(t)))
                                    .collect(),
                                barrer: u.barridos.iter().map(miembro::DepositoJson::de).collect(),
                                tx: hex::encode(sin.to_bytes()),
                            };
                            return self.reemplazar(i, p, tasa, true).await.map(Some);
                        }
                        _ => {
                            eprintln!(
                                "el lote {} no está en un bloque ni en la mempool: no se arma \
                                 otro encima",
                                u.lote.encabezado.numero
                            );
                            return Ok(None);
                        }
                    }
                }
            }
        }
        // Un lote nuevo como mucho cada `lotes_por_bloque` por punta: lo que llegue mientras
        // tanto entra en el siguiente. Lo de arriba (reemplazos y propuestas guardadas) no
        // espera.
        if self.lotes_por_bloque > 0 {
            let info = self.rpc.call("getblockchaininfo", vec![]).await?;
            let punta = info["bestblockhash"]
                .as_str()
                .context("getblockchaininfo sin bestblockhash")?
                .to_string();
            let sig = i.puente.ultimo().map_or(0, |e| e.numero + 1);
            match &i.ritmo {
                Some((p, desde)) if *p == punta => {
                    if sig.saturating_sub(*desde) >= self.lotes_por_bloque {
                        return Ok(None);
                    }
                }
                _ => i.ritmo = Some((punta, sig)),
            }
        }
        let tasa = self.tasa().await?;
        let h = self.hechos();
        let c_dep = i.puente.params().c_dep;
        let creditos: Vec<Firmada> = i
            .puente
            .barridos()
            .filter(|b| h.confirmaciones(&b.tx).is_some_and(|c| c >= c_dep))
            .map(|b| Firmada {
                tx: Tx::Deposito {
                    a: b.deposito.cuenta,
                    origen: b.deposito.origen,
                    monto: b.deposito.valor,
                },
                firma: None,
            })
            .collect();
        // Depósitos que ya no se pueden barrer (reembolsados, vencidos o chicos) se olvidan:
        // su dueño los recupera con el reembolso.
        let antes = i.depositos.len();
        i.depositos.retain(|d| {
            let ok = i.puente.puede_barrer(d, &h, tasa).is_ok();
            if !ok {
                eprintln!(
                    "depósito {} descartado: ya no se puede barrer",
                    texto(&d.origen)
                );
            }
            ok
        });
        let barrer: Vec<Deposito> = i
            .depositos
            .iter()
            .take(MAX_BARRIDOS_POR_LOTE)
            .copied()
            .collect();
        let minimo = minimo_retiro(tasa);
        i.pendientes.retener(
            i.puente.estado(),
            |t| !matches!(t.tx, Tx::Retiro { monto, .. } if monto < minimo),
        );
        if i.depositos.len() != antes {
            self.disco.guardar_depositos(&i.depositos)?;
        }
        let mut txs: Vec<Firmada> = creditos
            .iter()
            .cloned()
            .chain(i.pendientes.lista().iter().cloned())
            .collect();
        if txs.is_empty() && barrer.is_empty() {
            return Ok(None);
        }
        // Si una transacción no vale, se saca y se vuelve a intentar: un lote nunca la salta.
        let prop = loop {
            match i.puente.proponer(txs.clone(), &barrer, &h, tasa) {
                Ok(p) => break p,
                Err(PuenteError::Lote(LoteError::Tx(n, e))) if n < txs.len() => {
                    eprintln!("transacción {n} fuera del lote: {e}");
                    txs.remove(n);
                    // Sin nada que meter, no se propone un lote vacío (§ 13).
                    if txs.is_empty() && barrer.is_empty() {
                        return Ok(None);
                    }
                }
                Err(e) => return Err(e.into()),
            }
        };
        let firmas: Vec<_> = match &self.firmas {
            Firmas::Locales(llaves) => llaves
                .iter()
                .map(|sk| prop.gasto.firmar(sk))
                .collect::<Result<_, _>>()?,
            Firmas::Remotas(remotos) => {
                let pide = miembro::PideFirma {
                    lote: prop.lote.encabezado.numero,
                    tasa,
                    txs: prop
                        .lote
                        .txs
                        .iter()
                        .map(|t| hex::encode(codigo::firmada_a_bytes(t)))
                        .collect(),
                    barrer: barrer.iter().map(miembro::DepositoJson::de).collect(),
                    tx: hex::encode(prop.gasto.tx.to_bytes()),
                };
                let cuerpo = serde_json::to_vec(&pide)?;
                // Se guarda antes de pedir firmas: si no se publica, se vuelve a pedir este.
                self.disco.guardar_propuesta(&cuerpo)?;
                punto_de_prueba("propuesta-nueva");
                self.juntar(remotos, cuerpo, &prop, i).await?
            }
        };
        self.publicar(i, prop, firmas, &barrer, false).await
    }

    /// Tasa (quanta/vB) que paga la transacción de la publicación `u`, el último lote.
    fn tasa_pagada(i: &Interno, u: &Publicacion) -> Option<u64> {
        let entra = u128::from(i.anterior.as_ref()?.vigente().1)
            + u.barridos.iter().map(|d| u128::from(d.valor)).sum::<u128>();
        let sale: u128 = u.tx.outputs.iter().map(|o| u128::from(o.value.0)).sum();
        let tarifa = u64::try_from(entra.checked_sub(sale)?).ok()?;
        Some(tarifa / (u.tx.vsize() as u64).max(1))
    }

    /// Pide otra versión del lote de `p` con la tasa `tasa`: el mismo lote (misma huella), con
    /// más tarifa. Con `publicado`, `p` es el último lote publicado y se rehace sobre el puente
    /// de antes. Si con la tasa nueva cambia algo más que la tarifa, o se llegó al tope de
    /// versiones, no se reemplaza: error con el motivo (`docs/l2/federada.md` § 11).
    async fn reemplazar(
        &self,
        i: &mut Interno,
        p: miembro::PideFirma,
        tasa: u64,
        publicado: bool,
    ) -> anyhow::Result<(u64, Hash48)> {
        let Firmas::Remotas(remotos) = &self.firmas else {
            anyhow::bail!("solo con miembros separados");
        };
        let n = p.lote;
        let cuantas = i
            .versiones
            .as_ref()
            .filter(|v| v.lote == n)
            .map_or(1, |v| v.cuantas);
        ensure!(
            cuantas < miembro::MAX_VERSIONES,
            "el lote {n} ya tiene {cuantas} versiones: no se reemplaza más y la L2 queda \
             detenida (docs/l2/federada.md § 11)"
        );
        let vieja = hex::decode(&p.tx)
            .ok()
            .and_then(|b| Transaction::from_bytes(&b).ok())
            .context("propuesta: transacción de lote mal formada")?;
        let (txs, barrer) = Self::decodificar(&p)?;
        let base = if publicado {
            i.anterior
                .clone()
                .context("no está el puente de antes del lote")?
        } else {
            i.puente.clone()
        };
        let h = self.hechos();
        let prop = base.proponer(txs, &barrer, &h, tasa).map_err(|e| {
            anyhow::anyhow!(
                "el lote {n} ya no vale con la tasa {tasa}, así que no se reemplaza y la L2 \
                 queda detenida: {e} (docs/l2/federada.md § 11)"
            )
        })?;
        let huella = huella_lote(n, &prop.gasto.tx);
        ensure!(
            huella.is_some() && huella == huella_lote(n, &vieja),
            "con la tasa {tasa}, el lote {n} cambiaría algo más que la tarifa: no se reemplaza"
        );
        let nueva = miembro::PideFirma {
            tasa,
            tx: hex::encode(prop.gasto.tx.to_bytes()),
            ..p.clone()
        };
        let cuerpo = serde_json::to_vec(&nueva)?;
        // Se anota la versión antes de pedir firmas.
        let mut v = i
            .versiones
            .take()
            .filter(|v| v.lote == n)
            .unwrap_or_else(|| Versiones {
                lote: n,
                cuantas: 1,
                publicadas: i
                    .publicadas
                    .last()
                    .filter(|u| publicado && u.lote.encabezado.numero == n)
                    .map(|u| vec![hex::encode(u.tx.to_bytes())])
                    .unwrap_or_default(),
            });
        v.cuantas += 1;
        let guardado = self.disco.guardar_versiones(&serde_json::to_vec(&v)?);
        i.versiones = Some(v);
        guardado?;
        punto_de_prueba("versiones");
        self.disco.guardar_propuesta(&cuerpo)?;
        punto_de_prueba("propuesta");
        eprintln!(
            "lote {n}: su tasa {} quedó por debajo de la mínima {tasa}; se pide la versión {}",
            p.tasa,
            cuantas + 1
        );
        let firmas = self.juntar(remotos, cuerpo, &prop, i).await?;
        punto_de_prueba("firmas");
        self.publicar(i, prop, firmas, &barrer, publicado)
            .await
            .map(|r| r.unwrap_or_else(|| unreachable!()))
    }

    /// Las transacciones y los depósitos de una propuesta.
    fn decodificar(p: &miembro::PideFirma) -> anyhow::Result<(Vec<Firmada>, Vec<Deposito>)> {
        let txs = p
            .txs
            .iter()
            .map(|t| {
                hex::decode(t)
                    .ok()
                    .and_then(|b| codigo::firmada_de_bytes(&b).ok())
            })
            .collect::<Option<Vec<_>>>()
            .context("propuesta guardada: transacción mal formada")?;
        let barrer: Vec<Deposito> = p
            .barrer
            .iter()
            .map(|d| {
                Some(Deposito {
                    origen: outpoint(&d.origen)?,
                    valor: d.valor,
                    cuenta: h48(&d.cuenta)?,
                })
            })
            .collect::<Option<_>>()
            .context("propuesta guardada: depósito mal formado")?;
        Ok((txs, barrer))
    }

    /// Vuelve a pedir firmas para el lote ya propuesto `p`. Con `publicado`, `p` es otra
    /// versión del último lote publicado (un reemplazo por tarifa que un corte dejó a medias).
    async fn armar_propuesto(
        &self,
        i: &mut Interno,
        p: miembro::PideFirma,
        publicado: bool,
    ) -> anyhow::Result<(u64, Hash48)> {
        let Firmas::Remotas(remotos) = &self.firmas else {
            anyhow::bail!("solo con miembros separados");
        };
        let (txs, barrer) = Self::decodificar(&p)?;
        let base = if publicado {
            i.anterior
                .clone()
                .context("no está el puente de antes del lote")?
        } else {
            i.puente.clone()
        };
        let h = self.hechos();
        let prop = base
            .proponer(txs, &barrer, &h, p.tasa)
            .with_context(|| format!("la propuesta del lote {} ya no vale", p.lote))?;
        anyhow::ensure!(
            hex::encode(prop.gasto.tx.to_bytes()) == p.tx,
            "la propuesta guardada del lote {} no da la misma transacción",
            p.lote
        );
        let firmas = self
            .juntar(remotos, serde_json::to_vec(&p)?, &prop, i)
            .await?;
        punto_de_prueba("firmas");
        self.publicar(i, prop, firmas, &barrer, publicado)
            .await
            .map(|r| r.unwrap_or_else(|| unreachable!()))
    }

    /// Pide la firma a cada miembro a la vez, comprueba cada una con su llave pública y
    /// devuelve las válidas. Un miembro atrasado recibe antes los lotes que le faltan. Sin `k`
    /// firmas válidas, error: no se publica nada.
    async fn juntar(
        &self,
        remotos: &[Remoto],
        cuerpo: Vec<u8>,
        prop: &quantic_l2_federada::puente::Propuesta,
        i: &Interno,
    ) -> anyhow::Result<Vec<(usize, Vec<Vec<u8>>)>> {
        let k = usize::from(i.puente.params().k);
        let cuerpo = Arc::new(cuerpo);
        let mut validas = std::collections::BTreeMap::new();
        let mut en_el_limite = 0;
        let mut quienes: Vec<usize> = (0..remotos.len()).collect();
        for ronda in 0..2 {
            let mut set = tokio::task::JoinSet::new();
            for &j in &quienes {
                let (r, c, http) = (remotos[j].clone(), cuerpo.clone(), self.http.clone());
                set.spawn(async move { (j, pedir_miembro(&http, &r, "/firmar", &c).await) });
            }
            let mut atrasados = Vec::new();
            while let Some(hecho) = set.join_next().await {
                let Ok((j, r)) = hecho else { continue };
                let quien = remotos[j].indice;
                match r {
                    Ok((200, v)) => {
                        let f = serde_json::from_value::<miembro::Firma>(v)
                            .ok()
                            .filter(|f| f.indice == quien)
                            .and_then(|f| {
                                let partes = f
                                    .partes
                                    .iter()
                                    .map(hex::decode)
                                    .collect::<Result<Vec<_>, _>>()
                                    .ok()?;
                                Some((f.indice, partes))
                            });
                        match f {
                            Some(f) if prop.gasto.comprobar_firma(&remotos[j].pk, &f).is_ok() => {
                                validas.insert(quien, f);
                            }
                            _ => eprintln!("miembro {quien}: firma inválida, se descarta"),
                        }
                    }
                    Ok((409, v)) if v["falta_desde"].as_u64().is_some() && ronda == 0 => {
                        atrasados.push((j, v["falta_desde"].as_u64().unwrap_or(0)));
                    }
                    Ok((409, v)) if v["limite_gasto"] == true => {
                        en_el_limite += 1;
                        eprintln!(
                            "AVISO: miembro {quien} llegó a su límite de gasto en tarifas: {}",
                            v["error"]
                        );
                    }
                    Ok((c, v)) => eprintln!("miembro {quien} no firma: {c} {v}"),
                    Err(e) => eprintln!("miembro {quien}: {e:#}"),
                }
            }
            if atrasados.is_empty() {
                break;
            }
            quienes.clear();
            // Los lotes que le faltan se leen del disco por su número, de uno en uno: en
            // memoria solo quedan los que aún no son firmes (ver `republicar`).
            let sig = i.puente.ultimo().map_or(0, |e| e.numero + 1);
            for (j, desde) in atrasados {
                let quien = remotos[j].indice;
                let mut al_dia = desde < sig;
                if !al_dia {
                    eprintln!(
                        "miembro {quien}: dice que le falta desde el lote {desde}, y el que se \
                         propone es el {sig}: no se lo pone al día"
                    );
                }
                for n in desde..sig {
                    if !al_dia {
                        break;
                    }
                    let b = match self.disco.lote(n) {
                        Ok(Some(b)) => b,
                        Ok(None) => {
                            eprintln!(
                                "miembro {quien}: no se pudo ponerlo al día: falta el lote {n} \
                                 en el disco"
                            );
                            al_dia = false;
                            break;
                        }
                        Err(e) => {
                            eprintln!(
                                "miembro {quien}: no se pudo ponerlo al día: lote {n}: {e:#}"
                            );
                            al_dia = false;
                            break;
                        }
                    };
                    let b = hex::encode(b);
                    match pedir_miembro(&self.http, &remotos[j], "/publicado", b.as_bytes()).await {
                        Ok((200, _)) => {}
                        otro => {
                            eprintln!(
                                "miembro {quien}: no se pudo ponerlo al día en el lote {n}: \
                                 {otro:?}"
                            );
                            al_dia = false;
                        }
                    }
                }
                if al_dia {
                    quienes.push(j);
                }
            }
        }
        if validas.len() < k && en_el_limite > 0 {
            eprintln!(
                "AVISO: {en_el_limite} miembros están en su límite de gasto en tarifas \
                 (docs/l2/federada.md § 13): la L2 espera a que salgan lotes de su ventana; las \
                 transacciones siguen pendientes"
            );
        }
        ensure!(
            validas.len() >= k,
            "solo {} firmas válidas de las {k} que hacen falta: no se publica nada",
            validas.len()
        );
        Ok(validas.into_values().collect())
    }

    /// Completa, guarda, publica y avisa a los miembros.
    /// Con `reemplazo`, `prop` es otra versión del último lote publicado: reemplaza a la de
    /// disco y a la de `publicadas`, y `anterior` no cambia.
    async fn publicar(
        &self,
        i: &mut Interno,
        prop: quantic_l2_federada::puente::Propuesta,
        firmas: Vec<(usize, Vec<Vec<u8>>)>,
        barrer: &[Deposito],
        reemplazo: bool,
    ) -> anyhow::Result<Option<(u64, Hash48)>> {
        let tx = prop.gasto.completar(&firmas)?;
        let publicacion = prop.publicacion(tx);
        let numero = publicacion.lote.encabezado.numero;
        // Para avisar a los miembros: `republicar` puede sacar lotes de `publicadas`.
        let aviso = Arc::new(hex::encode(codigo::publicacion_a_bytes(&publicacion)));
        // Primero al disco; después al nodo. Una versión nueva se anota antes de mandarla:
        // cualquiera de las publicadas puede confirmarse.
        if let Some(v) = i.versiones.as_mut().filter(|v| v.lote == numero) {
            v.publicadas.push(hex::encode(publicacion.tx.to_bytes()));
            self.disco.guardar_versiones(&serde_json::to_vec(v)?)?;
        }
        let txid = quantic_crypto::ids::txid(&publicacion.tx);
        if reemplazo {
            self.disco.reemplazar_lote(numero, &publicacion)?;
            punto_de_prueba("reemplazado");
            i.puente = prop.siguiente().clone();
            match i.publicadas.last_mut() {
                Some(u) if u.lote.encabezado.numero == numero => *u = publicacion,
                _ => i.publicadas.push(publicacion),
            }
        } else {
            self.disco.guardar_lote(numero, &publicacion)?;
            i.anterior = Some(std::mem::replace(&mut i.puente, prop.siguiente().clone()));
            i.publicadas.push(publicacion);
        }
        let incluidas: Vec<Hash48> = prop.lote.txs.iter().map(Firmada::txid).collect();
        i.pendientes
            .retener(i.puente.estado(), |t| !incluidas.contains(&t.txid()));
        i.depositos.retain(|d| !barrer.contains(d));
        self.disco.guardar_pendientes(i.pendientes.lista())?;
        self.disco.guardar_depositos(&i.depositos)?;
        self.republicar(i).await;
        if let Firmas::Remotas(_) = &self.firmas {
            self.disco.borrar_propuesta()?;
            self.avisar(aviso);
        }
        Ok(Some((numero, txid)))
    }
}

/// Una petición autenticada a un miembro; comprueba que la respuesta también lo esté.
async fn pedir_miembro(
    http: &reqwest::Client,
    r: &Remoto,
    ruta: &str,
    cuerpo: &[u8],
) -> anyhow::Result<(u16, Value)> {
    let cab = autenticacion::pedido(&r.clave, "POST", ruta, quantic_web::ahora(), cuerpo);
    let mac = autenticacion::mac_de(&cab).context("autenticación")?;
    let resp = http
        .post(format!("{}{ruta}", r.url))
        .header(autenticacion::CABECERA, &cab)
        .body(cuerpo.to_vec())
        .send()
        .await?;
    let codigo = resp.status().as_u16();
    let a = resp
        .headers()
        .get(autenticacion::CABECERA)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let b = autenticacion::leer_limitado(resp, MAX_RESPUESTA_MIEMBRO).await?;
    autenticacion::comprobar_respuesta(&r.clave, &mac, codigo, &b, a.as_deref())
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((codigo, serde_json::from_slice(&b).unwrap_or(Value::Null)))
}

/// Lee la configuración, comprueba el nodo, reconstruye el estado desde el disco y atiende
/// hasta que se corte el proceso.
pub async fn servir(cfg: Config) -> anyhow::Result<()> {
    let rpc = cfg.servidor.rpc()?;
    cfg.servidor.comprobar_nodo(&rpc).await?;
    let l2 = &cfg.l2;
    let federacion = leer_llaves(&l2.federacion_llaves)?;
    let consejo = leer_llaves(&l2.consejo_llaves)?;
    let params = Parametros {
        federacion,
        k: l2.k,
        consejo,
        k_consejo: l2.k_consejo,
        t_r: l2.t_r,
        t_d: l2.t_d,
        c_dep: l2.c_dep,
        cuenta_tarifas: h48(&l2.cuenta_tarifas).context("cuenta_tarifas")?,
    };
    params.comprobar(&ChainParams::regtest())?;
    let firmas = match &l2.firmantes_archivo {
        Some(archivo) => {
            let firmantes = leer_firmantes(archivo)?;
            let miembros: Vec<Hash48> = params.federacion.iter().map(policy_key_hash).collect();
            let mut vistos = Vec::new();
            for sk in &firmantes {
                let kh = policy_key_hash(&sk.public());
                ensure!(
                    miembros.contains(&kh) && !vistos.contains(&kh),
                    "{}: una semilla no es de la federación o está repetida",
                    archivo.display()
                );
                vistos.push(kh);
            }
            ensure!(
                firmantes.len() >= usize::from(l2.k),
                "hacen falta {} firmantes y el archivo trae {}",
                l2.k,
                firmantes.len()
            );
            Firmas::Locales(firmantes.into_iter().take(usize::from(l2.k)).collect())
        }
        None => Firmas::Remotas(
            l2.miembros
                .iter()
                .map(|m| {
                    let pk = params
                        .federacion
                        .get(m.indice)
                        .with_context(|| format!("[[l2.miembros]]: no hay llave {}", m.indice))?
                        .clone();
                    Ok(Remoto {
                        url: m.url.trim_end_matches('/').to_string(),
                        indice: m.indice,
                        clave: autenticacion::leer_clave(&m.clave_archivo)?,
                        pk,
                    })
                })
                .collect::<anyhow::Result<_>>()?,
        ),
    };
    let inicial = outpoint(&l2.puente_inicial).context("puente_inicial")?;
    let h = PorRpc(&rpc);
    let salida = h
        .salida(&inicial)
        .context("el nodo no conoce puente_inicial (¿falta txindex = true?)")?;
    ensure!(
        salida.commitment == params.compromiso_puente(),
        "puente_inicial no paga a la salida puente de estos parámetros"
    );
    let mut puente = Puente::nuevo(params, ChainParams::regtest(), (inicial, salida.value.0))?;
    let disco = Disco::abrir(&l2.datos)?;
    // Los lotes se aplican de a uno, sin tenerlos todos en memoria. En `publicadas` quedan solo
    // los que todavía se pueden deshacer, como después de `republicar`: cada `OLVIDAR_CADA`
    // lotes, y en el último, si el último leído es firme, él y todos los anteriores salen (cada
    // lote gasta la salida puente del anterior).
    let mut publicadas = Vec::new();
    let mut anterior = None;
    let cargados = disco.recorrer_lotes(|p, ultimo| {
        if ultimo {
            anterior = Some(puente.clone());
        }
        puente.reaplicar(&p, &h).with_context(|| {
            format!(
                "el lote {} guardado no se puede volver a aplicar",
                p.lote.encabezado.numero
            )
        })?;
        publicadas.push(p);
        if (ultimo || publicadas.len() >= OLVIDAR_CADA)
            && publicadas.last().is_some_and(|u| {
                h.confirmaciones(&quantic_crypto::ids::txid(&u.tx))
                    .is_some_and(|c| c > MAX_REORG)
            })
        {
            publicadas.clear();
        }
        Ok(())
    })?;
    let (pendientes, fuera) = Pendientes::recalcular(puente.estado(), disco.pendientes()?);
    if fuera > 0 {
        eprintln!("{fuera} transacciones pendientes descartadas: ya no valen");
    }
    // El registro se reescribe al arrancar: sin la última entrada, si un corte la dejó a
    // medias, y sin las que ya no valen.
    disco.guardar_pendientes(pendientes.lista())?;
    let versiones = disco
        .versiones()?
        .map(|b| serde_json::from_slice::<Versiones>(&b))
        .transpose()
        .context("versiones.json mal formado")?;
    let interno = Interno {
        puente,
        anterior,
        versiones,
        publicadas,
        pendientes,
        depositos: disco.depositos()?,
        punta: None,
        ritmo: None,
    };
    eprintln!(
        "{cargados} lotes cargados ({} sin ser firmes), {} transacciones pendientes, {} \
         depósitos por barrer",
        interno.publicadas.len(),
        interno.pendientes.len(),
        interno.depositos.len()
    );
    let servicio = Arc::new(Servicio {
        rpc,
        disco,
        firmas,
        http: reqwest::Client::builder()
            .no_proxy()
            .timeout(ESPERA_MIEMBRO)
            .build()?,
        k: usize::from(l2.k),
        lotes_por_bloque: l2.lotes_por_bloque,
        interno: Mutex::new(interno),
        visitantes: Visitantes::new(&cfg.servidor),
        turnos: Semaphore::new(A_LA_VEZ),
    });
    {
        let mut i = servicio.interno.lock().await;
        servicio.republicar(&mut i).await;
        // Con varias versiones del último lote, se vuelve a avisar a los miembros cuál se sigue:
        // un corte entre guardarla y avisar los dejaría con otra.
        if let Some(u) = i.publicadas.last().filter(|_| i.versiones.is_some()) {
            servicio.avisar(Arc::new(hex::encode(codigo::publicacion_a_bytes(u))));
        }
    }
    servicio.vigilar_punta().await;
    let s = servicio.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(PUNTA_CADA_S)).await;
            s.vigilar_punta().await;
        }
    });
    let intervalo = l2.intervalo_lote_s;
    let s = servicio.clone();
    tokio::spawn(async move {
        let paso = Duration::from_secs(if intervalo == 0 { 10 } else { intervalo });
        loop {
            tokio::time::sleep(paso).await;
            let mut i = s.interno.lock().await;
            if intervalo > 0 {
                if let Err(e) = s.armar_lote(&mut i).await {
                    eprintln!("no se pudo armar un lote: {e:#}");
                }
            } else {
                s.republicar(&mut i).await;
            }
        }
    });
    let app = Router::new()
        .route("/estado", get(estado))
        .route("/cuenta/{id}", get(cuenta))
        .route("/lote/{n}", get(lote))
        .route("/tx", post(recibir_tx))
        .route("/deposito", post(deposito))
        .route("/armar", post(armar))
        .fallback(|| async { Error(StatusCode::NOT_FOUND, "no existe") })
        .layer(DefaultBodyLimit::max(MAX_CUERPO))
        .with_state(servicio)
        .layer(axum::middleware::map_response(|r| async {
            cabeceras(r, CSP)
        }));
    let escucha = tokio::net::TcpListener::bind(cfg.servidor.escuchar).await?;
    eprintln!(
        "{}\nServicio de la L2 (regtest) en http://{}",
        quantic_wallet_aviso(),
        escucha.local_addr()?
    );
    axum::serve(
        escucha,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn quantic_wallet_aviso() -> &'static str {
    "AVISO: regtest. Las monedas de esta red no tienen valor."
}

type Servido = Arc<Servicio>;

/// Cuenta al visitante, toma un turno y limita el tiempo.
async fn atender<F>(s: &Servicio, par: SocketAddr, h: &HeaderMap, f: F) -> Response
where
    F: Future<Output = Result<Value, Error>>,
{
    if let Err(e) = s.visitantes.contar(par, h) {
        return e.into_response();
    }
    let Ok(_turno) = s.turnos.try_acquire() else {
        return Error(
            StatusCode::SERVICE_UNAVAILABLE,
            "ocupado: vuelva a intentar",
        )
        .into_response();
    };
    match tokio::time::timeout(TIEMPO_MAX, f).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => e.into_response(),
        Err(_) => Error(StatusCode::GATEWAY_TIMEOUT, "tardó demasiado").into_response(),
    }
}

fn mala(m: &'static str) -> Error {
    Error(StatusCode::BAD_REQUEST, m)
}

fn interno(e: impl std::fmt::Display) -> Error {
    eprintln!("error: {e:#}");
    Error(
        StatusCode::BAD_GATEWAY,
        "no se pudo completar: vea el registro del servicio",
    )
}

async fn estado(
    State(s): State<Servido>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
) -> Response {
    atender(&s, par, &h, async {
        let i = s.interno.lock().await;
        let (o, v) = i.puente.vigente();
        Ok(json!({
            "red": "regtest",
            "aviso": quantic_wallet_aviso(),
            "lote": i.puente.ultimo().map(|e| e.numero),
            "raiz_estado": hex::encode(i.puente.estado().raiz().0),
            "puente": texto(&o),
            "valor_puente": v,
            "deuda": i.puente.deuda().to_string(),
            "pendientes": i.pendientes.len(),
            "depositos": i.depositos.len(),
            "barridos": i.puente.barridos().count(),
            "lotes_en_vuelo": i.publicadas.len(),
            "versiones": i.versiones.as_ref().map(|v| json!({
                "lote": v.lote,
                "cuantas": v.cuantas,
                "publicadas": v.publicadas.len(),
            })),
        }))
    })
    .await
}

async fn cuenta(
    State(s): State<Servido>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Ruta(id): Ruta<String>,
) -> Response {
    atender(&s, par, &h, async {
        let id = h48(&id).ok_or(mala("id de cuenta: 96 caracteres hexadecimales"))?;
        let c = s.interno.lock().await.puente.estado().cuenta(&id);
        Ok(json!({ "saldo": c.saldo, "nonce": c.nonce }))
    })
    .await
}

async fn lote(
    State(s): State<Servido>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Ruta(n): Ruta<String>,
) -> Response {
    atender(&s, par, &h, async {
        let n: u64 = (n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit()))
            .then(|| n.parse().ok())
            .flatten()
            .ok_or(mala("número de lote inválido"))?;
        let b = s
            .disco
            .lote(n)
            .map_err(interno)?
            .ok_or(Error(StatusCode::NOT_FOUND, "no hay ese lote"))?;
        Ok(json!({ "numero": n, "hex": hex::encode(b) }))
    })
    .await
}

async fn recibir_tx(
    State(s): State<Servido>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    cuerpo: String,
) -> Response {
    atender(&s, par, &h, async {
        let b = hex::decode(cuerpo.trim()).map_err(|_| mala("se espera hexadecimal"))?;
        let t = codigo::firmada_de_bytes(&b).map_err(|_| mala("transacción mal formada"))?;
        if !matches!(t.tx, Tx::Transferencia { .. } | Tx::Retiro { .. }) {
            return Err(mala(
                "solo transferencias y retiros: los depósitos van por /deposito",
            ));
        }
        if let Tx::Retiro { monto, .. } = t.tx
            && monto < minimo_retiro(s.tasa_propia().await.map_err(interno)?)
        {
            return Err(mala("retiro por debajo del mínimo"));
        }
        let mut i = s.interno.lock().await;
        if i.pendientes.len() >= MAX_PENDIENTES {
            return Err(Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "demasiadas pendientes: espere al próximo lote",
            ));
        }
        // Se prueba sobre el estado con las pendientes ya aplicadas, y solo se responde
        // «aceptada» cuando está sincronizada en disco.
        let id = t.txid();
        match i.pendientes.aceptar(t, |t| s.disco.anadir_pendiente(t)) {
            Ok(()) => Ok(json!({ "txid": hex::encode(id.0) })),
            Err(Rechazo::Tx(err)) => {
                eprintln!("transacción rechazada: {err}");
                Err(mala(
                    "la transacción no vale sobre el estado y las pendientes",
                ))
            }
            Err(Rechazo::Disco(e)) => Err(interno(format!("{e:#}"))),
        }
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PideDeposito {
    origen: String,
    cuenta: String,
}

async fn deposito(
    State(s): State<Servido>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    cuerpo: String,
) -> Response {
    atender(&s, par, &h, async {
        let p: PideDeposito =
            serde_json::from_str(&cuerpo).map_err(|_| mala("se espera {origen, cuenta}"))?;
        let origen = outpoint(&p.origen).ok_or(mala("origen: txid:vout"))?;
        let cuenta = h48(&p.cuenta).ok_or(mala("cuenta: 96 caracteres hexadecimales"))?;
        let tasa = s.tasa_propia().await.map_err(interno)?;
        let mut i = s.interno.lock().await;
        if i.depositos.len() >= MAX_DEPOSITOS {
            return Err(Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "demasiados depósitos",
            ));
        }
        let ya = i.depositos.iter().any(|d| d.origen == origen)
            || i.puente.barridos().any(|b| b.deposito.origen == origen)
            || i.puente.estado().acreditado(&origen);
        if ya {
            return Err(mala("ese depósito ya está registrado"));
        }
        let hechos = s.hechos();
        let (salida, _) = hechos
            .sin_gastar(&origen)
            .ok_or(mala("esa salida no está sin gastar en un bloque"))?;
        let d = Deposito {
            origen,
            valor: salida.value.0,
            cuenta,
        };
        i.puente.puede_barrer(&d, &hechos, tasa).map_err(|e| {
            eprintln!("depósito rechazado: {e}");
            mala("no es un depósito de esa cuenta que se pueda barrer ahora")
        })?;
        i.depositos.push(d);
        s.disco.guardar_depositos(&i.depositos).map_err(interno)?;
        Ok(json!({ "valor": d.valor }))
    })
    .await
}

async fn armar(
    State(s): State<Servido>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
) -> Response {
    atender(&s, par, &h, async {
        let mut i = s.interno.lock().await;
        match s.armar_lote(&mut i).await.map_err(interno)? {
            Some((n, txid)) => Ok(json!({ "lote": n, "txid": hex::encode(txid.0) })),
            None => Ok(json!({ "lote": null })),
        }
    })
    .await
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// § 12: la tasa del lote es la mayor entre la mínima propia y la k-ésima más baja de los
    /// miembros. Con menos de `k` respuestas, ninguna.
    #[test]
    fn tasa_del_lote_con_nodos_que_no_coinciden() {
        // Todos iguales: la de siempre.
        assert_eq!(tasa_del_lote(2, vec![2; 15], 11), Some(2));
        // El nodo del coordinador se reinició (2) y 7 miembros siguen en 41.
        let mut v = vec![2; 8];
        v.extend([41; 7]);
        assert_eq!(tasa_del_lote(2, v.clone(), 11), Some(41));
        // Al revés: el coordinador en 41 y 7 miembros en 2.
        assert_eq!(tasa_del_lote(41, v, 11), Some(41));
        // 4 mentirosos con mínimas altas, o enormes, no la mueven.
        let mut v = vec![3; 11];
        v.extend([60; 4]);
        assert_eq!(tasa_del_lote(3, v, 11), Some(3));
        let mut v = vec![3; 11];
        v.extend([u64::MAX; 4]);
        assert_eq!(tasa_del_lote(3, v, 11), Some(3));
        // Con toda la red en 121 (por encima del tope de los miembros), la de la red.
        assert_eq!(tasa_del_lote(121, vec![121; 15], 11), Some(121));
        // 4 mentirosos con mínimas bajas no la bajan de la propia.
        let mut v = vec![10; 11];
        v.extend([1; 4]);
        assert_eq!(tasa_del_lote(10, v, 11), Some(10));
        // Con 10 respuestas no hay tasa; con k = 0, tampoco.
        assert_eq!(tasa_del_lote(2, vec![2; 10], 11), None);
        assert_eq!(tasa_del_lote(2, vec![2; 15], 0), None);
    }

    /// Un miembro firma hasta el doble de su mínima o hasta el tope, lo que sea mayor.
    #[test]
    fn tasa_maxima_de_un_miembro() {
        assert_eq!(tasa_maxima(2, 64), 64);
        assert_eq!(tasa_maxima(41, 64), 82);
        assert_eq!(tasa_maxima(u64::MAX, 64), u64::MAX);
        assert_eq!(tasa_maxima(2, 0), 4);
    }

    const BASE: &str = "[servidor]\nred = 'regtest'\nrpc_usuario = 'l2'\nrpc_contrasena_archivo = 'c'\n\
        [l2]\ndatos = 'd'\nfederacion_llaves = 'f'\nfirmantes_archivo = 's'\nconsejo_llaves = 'k'\n\
        k = 11\nk_consejo = 5\nt_r = 40\nt_d = 60\n";

    fn cfg(extra: &str) -> anyhow::Result<Config> {
        let id = "ab".repeat(48);
        let o = format!("{}:0", "cd".repeat(48));
        Config::de_texto(&format!(
            "{BASE}cuenta_tarifas = '{id}'\npuente_inicial = '{o}'\n{extra}"
        ))
    }

    #[test]
    fn solo_regtest_y_loopback() {
        let c = cfg("").unwrap();
        assert!(c.servidor.escuchar.ip().is_loopback());
        assert_eq!(c.l2.c_dep, 30);
        for red in ["testnet", "mainnet"] {
            let t = format!(
                "{}cuenta_tarifas = '{}'\npuente_inicial = '{}:0'\n",
                BASE.replace("red = 'regtest'", &format!("red = '{red}'")),
                "ab".repeat(48),
                "cd".repeat(48)
            );
            let e = Config::de_texto(&t).err().unwrap().to_string();
            assert!(
                e.contains("solo funciona en regtest") || e.contains("mainnet"),
                "{e}"
            );
        }
        // Ni con escuchar_fuera_de_localhost.
        let t = format!(
            "{}cuenta_tarifas = '{}'\npuente_inicial = '{}:0'\n",
            BASE.replace(
                "red = 'regtest'",
                "red = 'regtest'\nescuchar = '0.0.0.0:9000'\nescuchar_fuera_de_localhost = true"
            ),
            "ab".repeat(48),
            "cd".repeat(48)
        );
        let e = Config::de_texto(&t).err().unwrap().to_string();
        assert!(e.contains("solo escucha en loopback"), "{e}");
    }

    #[test]
    fn el_ejemplo_es_valido_con_sus_pendientes() {
        let t = include_str!("../servicio.regtest.toml.example")
            .replace(
                "cuenta_tarifas = \"PENDIENTE(usuario)\"",
                &format!("cuenta_tarifas = \"{}\"", "ab".repeat(48)),
            )
            .replace(
                "puente_inicial = \"PENDIENTE(usuario)\"",
                &format!("puente_inicial = \"{}:0\"", "cd".repeat(48)),
            );
        let c = Config::de_texto(&t).unwrap();
        assert_eq!(c.servidor.peticiones_por_minuto, 120);
        assert!(c.servidor.escuchar.ip().is_loopback());
        // El ejemplo trae la lista exacta de métodos.
        assert!(
            include_str!("../servicio.regtest.toml.example")
                .contains(&format!("l2:{}\"]", METODOS.join(",")))
        );
        // Con los PENDIENTE(usuario) sin llenar, no arranca.
        assert!(Config::de_texto(include_str!("../servicio.regtest.toml.example")).is_err());
    }

    #[test]
    fn firmantes_o_miembros_y_no_los_dos() {
        let base = include_str!("../servicio.regtest.toml.example")
            .replace(
                "cuenta_tarifas = \"PENDIENTE(usuario)\"",
                &format!("cuenta_tarifas = \"{}\"", "ab".repeat(48)),
            )
            .replace(
                "puente_inicial = \"PENDIENTE(usuario)\"",
                &format!("puente_inicial = \"{}:0\"", "cd".repeat(48)),
            );
        let sin_firmantes = base.replace("firmantes_archivo = ", "# firmantes_archivo = ");
        let miembros = |n: usize, url: &str, repetido: bool| -> String {
            (0..n)
                .map(|i| {
                    let indice = if repetido && i == 1 { 0 } else { i };
                    format!(
                        "[[l2.miembros]]\nurl = \"{url}:{}\"\nindice = {indice}\n\
                         clave_archivo = \"h{i}\"\n",
                        8100 + i
                    )
                })
                .collect()
        };
        let local = "http://127.0.0.1";
        Config::de_texto(&format!("{sin_firmantes}{}", miembros(11, local, false))).unwrap();
        Config::de_texto(&format!(
            "{sin_firmantes}{}",
            miembros(15, "http://[::1]", false)
        ))
        .unwrap();
        for (t, dice) in [
            (sin_firmantes.clone(), "hace falta firmantes_archivo"),
            (
                format!("{base}{}", miembros(11, local, false)),
                "hace falta firmantes_archivo",
            ),
            (
                format!("{sin_firmantes}{}", miembros(10, local, false)),
                "al menos k = 11",
            ),
            (
                format!("{sin_firmantes}{}", miembros(11, "http://10.0.0.2", false)),
                "no es loopback",
            ),
            (
                format!(
                    "{sin_firmantes}{}",
                    miembros(11, "http://127.0.0.1.otro.com", false)
                ),
                "no es loopback",
            ),
            (
                format!("{sin_firmantes}{}", miembros(11, local, true)),
                "está repetido",
            ),
        ] {
            let e = format!("{:#}", Config::de_texto(&t).err().unwrap());
            assert!(e.contains(dice), "{e}");
        }
    }

    #[test]
    fn campos_mal_formados() {
        let t = format!(
            "{BASE}cuenta_tarifas = 'xx'\npuente_inicial = '{}:0'\n",
            "cd".repeat(48)
        );
        assert!(Config::de_texto(&t).is_err());
        let t = format!(
            "{BASE}cuenta_tarifas = '{}'\npuente_inicial = 'nada'\n",
            "ab".repeat(48)
        );
        assert!(Config::de_texto(&t).is_err());
        assert!(cfg("otra = 1\n").is_err(), "campo desconocido");
        assert!(outpoint(&format!("{}:x", "cd".repeat(48))).is_none());
        assert!(outpoint(&format!("{}:1", "cd".repeat(47))).is_none());
        assert_eq!(outpoint(&format!("{}:3", "cd".repeat(48))).unwrap().vout, 3);
    }
}
