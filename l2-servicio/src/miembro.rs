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
    io::Write,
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
struct Firmados {
    ruta: PathBuf,
    mapa: BTreeMap<u64, Hash48>,
}

impl Firmados {
    /// Lee el registro. Una última línea sin terminar es una firma que no se llegó a dar (se
    /// anota y se sincroniza antes de darla): se descarta. Cualquier otra cosa mal formada es un
    /// error.
    fn abrir(dir: &Path) -> anyhow::Result<Self> {
        let ruta = dir.join(FIRMADOS);
        let mut mapa = BTreeMap::new();
        if let Ok(t) = std::fs::read_to_string(&ruta) {
            let completo = t.ends_with('\n') || t.is_empty();
            let lineas: Vec<&str> = t.split('\n').collect();
            let hasta = lineas.len() - 1; // la última es la parte tras el último '\n'
            for (i, l) in lineas[..hasta].iter().enumerate() {
                let (n, h) = l
                    .split_once(' ')
                    .and_then(|(n, h)| Some((n.parse::<u64>().ok()?, h48(h)?)))
                    .with_context(|| format!("{FIRMADOS}: línea {} mal formada", i + 1))?;
                ensure!(
                    mapa.insert(n, h).is_none(),
                    "{FIRMADOS}: el lote {n} aparece dos veces"
                );
            }
            if !completo {
                // Se corta lo que sobra para que la próxima línea empiece bien.
                let sano = t.len() - lineas[hasta].len();
                let f = OpenOptions::new().write(true).open(&ruta)?;
                f.set_len(sano as u64)?;
                f.sync_all()?;
            }
        }
        Ok(Self { ruta, mapa })
    }

    /// Anota una firma y la sincroniza.
    fn anotar(&mut self, n: u64, h: Hash48) -> anyhow::Result<()> {
        let nuevo = !self.ruta.exists();
        let mut f = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.ruta)?;
        f.write_all(format!("{n} {}\n", hex::encode(h.0)).as_bytes())?;
        f.sync_data()?;
        #[cfg(unix)]
        if nuevo && let Some(d) = self.ruta.parent() {
            std::fs::File::open(d)?.sync_all()?;
        }
        #[cfg(not(unix))]
        let _ = nuevo;
        self.mapa.insert(n, h);
        Ok(())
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
        match i.firmados.mapa.get(&p.lote) {
            Some(otra) if *otra != hash => {
                return Err(conflicto(json!({
                    "error": format!("ya firmé otro lote con el número {}: no firmo dos", p.lote)
                })));
            }
            Some(_) => {}
            None => i
                .firmados
                .anotar(p.lote, hash)
                .map_err(|e| Falla(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?,
        }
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

/// Lee la configuración, reconstruye su estado desde sus propios lotes y atiende.
pub async fn servir_miembro(cfg: ConfigMiembro) -> anyhow::Result<()> {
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
    let disco = Disco::abrir(&m.datos)?;
    for p in disco.lotes()? {
        puente.reaplicar(&p, &h).with_context(|| {
            format!(
                "el lote {} guardado no se puede volver a aplicar",
                p.lote.encabezado.numero
            )
        })?;
    }
    let firmados = Firmados::abrir(&m.datos)?;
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
        let mut f = Firmados::abrir(&d).unwrap();
        f.anotar(0, Hash48([1; 48])).unwrap();
        f.anotar(1, Hash48([2; 48])).unwrap();
        // Una firma que se estaba anotando cuando se cortó: no se había dado.
        let mut a = OpenOptions::new()
            .append(true)
            .open(d.join(FIRMADOS))
            .unwrap();
        a.write_all(b"2 abcd").unwrap();
        drop(a);
        let mut f = Firmados::abrir(&d).unwrap();
        assert_eq!(f.mapa.len(), 2);
        assert_eq!(f.mapa[&1], Hash48([2; 48]));
        f.anotar(2, Hash48([3; 48])).unwrap();
        assert_eq!(Firmados::abrir(&d).unwrap().mapa.len(), 3);
        // Una línea mal formada en medio, o un lote repetido: error.
        std::fs::write(d.join(FIRMADOS), "0 zz\n1 aa\n").unwrap();
        assert!(Firmados::abrir(&d).is_err());
        let h = hex::encode([1u8; 48]);
        std::fs::write(d.join(FIRMADOS), format!("0 {h}\n0 {h}\n")).unwrap();
        assert!(Firmados::abrir(&d).is_err());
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
