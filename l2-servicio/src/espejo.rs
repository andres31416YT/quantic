//! Espejo de los lotes de la L2 (`quantic-l2-espejo`), **solo regtest**: la D7 del diseño pide
//! al menos dos espejos independientes de la federación.
//!
//! Un espejo no tiene llaves ni firma nada. Copia cada lote de sus fuentes (el servicio, un
//! miembro u otro espejo) y lo **verifica por su cuenta** antes de guardarlo: su transacción
//! tiene que estar en un bloque según su propio nodo, y el lote tiene que aplicarse sobre el
//! estado que ya verificó (`Puente::reaplicar`: firmas de la L2, nonces, saldos, depósitos,
//! retiros, raíces). Después guarda y sirve todo (`GET /lote/<n>`, `GET /estado`), así que el
//! estado de la L2 se puede reconstruir solo desde un espejo, con el servicio apagado.
//!
//! **Detecta a una fuente que miente.** Para cada lote pide la copia a todas sus fuentes:
//! - si una da bytes que no se pueden leer, que dicen otro número, o cuya transacción está en un
//!   bloque y aun así no se aplican, miente;
//! - si una da un lote distinto del que el espejo verificó con ese número, también miente.
//!
//! Lo anota en su registro y en `GET /estado`, y sigue con las demás fuentes. No hay `POST`.
//!
//! **Solo es mentira lo que se demuestra con los datos de la fuente.** Si falla el disco propio
//! o el nodo propio (no responde, o responde un error que no es «esa transacción no está»), el
//! lote no se copia, no se acusa a nadie y se reintenta en la ronda siguiente. Se cuenta en
//! `GET /estado` (`fallos_propios`). Un lote que deja de estar en un bloque mientras se
//! verifica (una reorganización) tampoco prueba nada.

use std::{net::SocketAddr, path::Path, sync::Arc, time::Duration};

use anyhow::{Context, ensure};
use axum::{
    Router,
    extract::{Path as Ruta, State},
    http::{HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use quantic_cli::rpc::Rpc;
use quantic_consensus::{ChainParams, Network};
use quantic_l2_federada::{
    codigo,
    puente::{Hechos, Parametros, Puente},
};
use quantic_web::{Servidor, ServidorToml, cabeceras};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use crate::{CSP, PorRpc, bloquear, c_dep, disco::Disco, h48, hx, leer_llaves, outpoint};
use quantic_primitives::{Amount, Decodable, Hash48, OutPoint, Transaction, TxOut};

/// Lo que dice quanticd de una transacción que no tiene (ni en la mempool ni en la cadena
/// activa). Cualquier otro error es un fallo del nodo propio.
const NO_ESTA: &str = "no está en la mempool ni en la cadena activa";

/// Los hechos de la cadena según el nodo propio, separando «no está» de «el nodo falló». El
/// primer fallo queda anotado: con él, nada de lo que se verificó prueba que una fuente mienta.
struct Vigilado<'a> {
    rpc: &'a Rpc,
    fallo: std::sync::Mutex<Option<String>>,
}

impl<'a> Vigilado<'a> {
    fn new(rpc: &'a Rpc) -> Self {
        Self {
            rpc,
            fallo: std::sync::Mutex::new(None),
        }
    }

    fn fallar(&self, que: String) {
        if let Ok(mut f) = self.fallo.lock() {
            f.get_or_insert(que);
        }
    }

    fn fallo(&self) -> Option<String> {
        self.fallo
            .lock()
            .map_or(Some("candado envenenado".into()), |f| f.clone())
    }

    /// `Some(v)`: respondió. `None`: no está (o falló, y queda anotado).
    fn llamar(&self, metodo: &str, params: Vec<Value>) -> Option<Value> {
        match bloquear(self.rpc.call(metodo, params)) {
            Ok(v) => Some(v),
            Err(e) => {
                let t = format!("{e:#}");
                if !t.contains(NO_ESTA) {
                    self.fallar(format!("{metodo}: {t}"));
                }
                None
            }
        }
    }

    /// Una respuesta que no tiene la forma esperada también es un fallo del nodo.
    fn mal<T>(&self, metodo: &str) -> Option<T> {
        self.fallar(format!("{metodo}: respuesta con otra forma"));
        None
    }
}

impl Hechos for Vigilado<'_> {
    fn confirmaciones(&self, txid: &Hash48) -> Option<u32> {
        let v = self.llamar("getrawtransaction", vec![hx(txid), json!(true)])?;
        match v["confirmations"].as_u64() {
            Some(c) => u32::try_from(c).ok().filter(|c| *c > 0),
            None if v["in_mempool"] == json!(true) => None,
            None => self.mal("getrawtransaction"),
        }
    }

    fn sin_gastar(&self, o: &OutPoint) -> Option<(TxOut, u32)> {
        let v = self.llamar("gettxout", vec![hx(&o.txid), json!(o.vout)])?;
        if v.is_null() {
            return None; // gastada o desconocida: es una respuesta, no un fallo
        }
        let leida = (|| {
            let c = h48(v["commitment"].as_str()?)?;
            let confs = u32::try_from(v["confirmations"].as_u64()?).ok()?;
            Some((TxOut::pay(Amount(v["value"].as_u64()?), c), confs))
        })();
        leida.or_else(|| self.mal("gettxout"))
    }

    fn salida(&self, o: &OutPoint) -> Option<TxOut> {
        let v = self.llamar("getrawtransaction", vec![hx(&o.txid), json!(false)])?;
        let tx = v
            .as_str()
            .and_then(|h| hex::decode(h).ok())
            .and_then(|b| Transaction::from_bytes(&b).ok());
        match tx {
            Some(tx) => tx.outputs.get(usize::try_from(o.vout).ok()?).cloned(),
            None => self.mal("getrawtransaction"),
        }
    }
}

/// Por qué no se copió un lote.
enum NoCopia {
    /// Demostrado con los datos de la fuente.
    Miente(String),
    /// Falló el disco o el nodo propio: no prueba nada de la fuente.
    Propio(String),
}

/// Tope de un lote que se baja de una fuente: el tope de una transacción de lote, en
/// hexadecimal, con margen.
const MAX_LOTE: usize = 16 * 1024 * 1024;
/// Cuánto se espera a una fuente.
const ESPERA_FUENTE: Duration = Duration::from_secs(20);
/// Peticiones atendidas a la vez.
const A_LA_VEZ: usize = 8;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toml {
    servidor: ServidorToml,
    espejo: EspejoToml,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EspejoToml {
    datos: std::path::PathBuf,
    federacion_llaves: std::path::PathBuf,
    consejo_llaves: std::path::PathBuf,
    k: u8,
    k_consejo: u8,
    t_r: u32,
    t_d: u32,
    #[serde(default = "c_dep")]
    c_dep: u32,
    cuenta_tarifas: String,
    puente_inicial: String,
    /// De dónde copia: `http://127.0.0.1:<puerto>` (solo loopback).
    fuentes: Vec<String>,
    /// Segundos entre rondas de copia.
    #[serde(default = "cada_s")]
    cada_s: u64,
}

fn cada_s() -> u64 {
    10
}

/// Configuración comprobada de un espejo.
pub struct ConfigEspejo {
    /// La sección `[servidor]`.
    pub servidor: Servidor,
    e: EspejoToml,
}

impl ConfigEspejo {
    /// Lee y comprueba el archivo.
    pub fn leer(ruta: &Path) -> anyhow::Result<Self> {
        let t = std::fs::read_to_string(ruta).with_context(|| format!("{}", ruta.display()))?;
        Self::de_texto(&t)
    }

    /// Solo regtest y solo loopback, también para las fuentes.
    pub fn de_texto(t: &str) -> anyhow::Result<Self> {
        let t: Toml = toml::from_str(t)?;
        let servidor = t.servidor.comprobar("el espejo de la L2", 600)?;
        ensure!(
            servidor.params.network == Network::Regtest,
            "el espejo de la L2 solo funciona en regtest: no arranca en {}",
            servidor.params.network.name()
        );
        ensure!(
            servidor.escuchar.ip().is_loopback(),
            "el espejo de la L2 solo escucha en loopback (127.0.0.1 o ::1), no en {}",
            servidor.escuchar
        );
        ensure!(
            outpoint(&t.espejo.puente_inicial).is_some(),
            "puente_inicial: tiene que ser txid:vout"
        );
        ensure!(
            h48(&t.espejo.cuenta_tarifas).is_some(),
            "cuenta_tarifas: 96 caracteres hexadecimales"
        );
        ensure!(
            !t.espejo.fuentes.is_empty(),
            "[espejo]: falta alguna fuente"
        );
        for (i, f) in t.espejo.fuentes.iter().enumerate() {
            ensure!(
                f.starts_with("http://127.0.0.1:") || f.starts_with("http://[::1]:"),
                "[espejo]: la fuente {f} no es loopback (http://127.0.0.1:<puerto>)"
            );
            ensure!(
                !t.espejo.fuentes[..i].contains(f),
                "[espejo]: la fuente {f} está repetida"
            );
        }
        ensure!(
            t.espejo.cada_s >= 1,
            "[espejo]: cada_s tiene que ser al menos 1"
        );
        Ok(Self {
            servidor,
            e: t.espejo,
        })
    }
}

/// Lo que se sabe de una fuente.
struct Fuente {
    url: String,
    mentiras: u64,
    ultima_mentira: Option<String>,
}

struct Interno {
    puente: Puente,
    fuentes: Vec<Fuente>,
    /// Veces que no se pudo verificar un lote por un fallo del disco o del nodo propio.
    fallos_propios: u64,
    ultimo_fallo_propio: Option<String>,
}

/// Un espejo en marcha.
pub struct Espejo {
    rpc: Rpc,
    disco: Disco,
    http: reqwest::Client,
    interno: Mutex<Interno>,
    turnos: Semaphore,
}

/// Lo que dio una fuente para un lote.
enum Copia {
    Bytes(Vec<u8>),
    NoLaTiene,
    Falla(String),
}

impl Espejo {
    async fn bajar(&self, url: &str, n: u64) -> Copia {
        let r = match self.http.get(format!("{url}/lote/{n}")).send().await {
            Ok(r) => r,
            Err(e) => return Copia::Falla(format!("{e}")),
        };
        if r.status() == StatusCode::NOT_FOUND {
            return Copia::NoLaTiene;
        }
        if !r.status().is_success() {
            return Copia::Falla(format!("respondió {}", r.status()));
        }
        let b = match crate::autenticacion::leer_limitado(r, MAX_LOTE).await {
            Ok(b) => b,
            Err(e) => return Copia::Falla(format!("{e:#}")),
        };
        let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
        match v["hex"].as_str().and_then(|h| hex::decode(h).ok()) {
            Some(b) => Copia::Bytes(b),
            None => Copia::Bytes(Vec::new()),
        }
    }

    /// `Ok(true)`: el lote vale y se guardó. `Ok(false)`: su transacción todavía no está en un
    /// bloque según el nodo propio; puede ser verdad, se vuelve a intentar.
    /// `Err(Miente)`: la fuente miente. `Err(Propio)`: falló el disco o el nodo propio.
    async fn verificar(&self, i: &mut Interno, n: u64, b: &[u8]) -> Result<bool, NoCopia> {
        let p = codigo::publicacion_de_bytes(b)
            .map_err(|_| NoCopia::Miente("lote mal formado".to_string()))?;
        if p.lote.encabezado.numero != n {
            return Err(NoCopia::Miente(format!(
                "pedí el lote {n} y dio el {}",
                p.lote.encabezado.numero
            )));
        }
        let propio = |h: &Vigilado| {
            h.fallo()
                .map(|f| NoCopia::Propio(format!("mi nodo falló al verificar el lote {n}: {f}")))
        };
        let txid = quantic_crypto::ids::txid(&p.tx);
        let h = Vigilado::new(&self.rpc);
        let confs = h.confirmaciones(&txid);
        if let Some(e) = propio(&h) {
            return Err(e);
        }
        if confs.is_none() {
            return Ok(false);
        }
        let mut nuevo = i.puente.clone();
        if let Err(e) = nuevo.reaplicar(&p, &h) {
            if let Some(e) = propio(&h) {
                return Err(e);
            }
            // Si una reorganización lo sacó del bloque entre tanto, no prueba nada.
            let h = Vigilado::new(&self.rpc);
            let sigue = h.confirmaciones(&txid);
            if let Some(e) = propio(&h) {
                return Err(e);
            }
            if sigue.is_none() {
                return Ok(false);
            }
            return Err(NoCopia::Miente(format!("el lote {n} no se aplica: {e}")));
        }
        self.disco.guardar_lote(n, &p).map_err(|e| {
            NoCopia::Propio(format!("no se pudo guardar el lote {n} en mi disco: {e:#}"))
        })?;
        i.puente = nuevo;
        Ok(true)
    }

    fn mentira(f: &mut Fuente, que: String) {
        eprintln!("la fuente {} miente: {que}", f.url);
        f.mentiras += 1;
        f.ultima_mentira = Some(que);
    }

    /// Copia todos los lotes nuevos que pueda verificar. Devuelve cuántos copió.
    async fn ronda(&self) -> u64 {
        let mut copiados = 0;
        loop {
            // Sin el candado mientras baja: `GET /estado` sigue respondiendo. Solo esta tarea
            // cambia el estado, así que `n` no se mueve entre tanto.
            let (n, urls) = {
                let i = self.interno.lock().await;
                let n = i.puente.ultimo().map_or(0, |e| e.numero + 1);
                (
                    n,
                    i.fuentes.iter().map(|f| f.url.clone()).collect::<Vec<_>>(),
                )
            };
            let mut copias = Vec::with_capacity(urls.len());
            for u in &urls {
                copias.push(self.bajar(u, n).await);
            }
            let mut i = self.interno.lock().await;
            let mut bueno: Option<Vec<u8>> = None;
            for (j, c) in copias.iter().enumerate() {
                let Copia::Bytes(b) = c else { continue };
                if bueno.is_some() {
                    continue;
                }
                match self.verificar(&mut i, n, b).await {
                    Ok(true) => bueno = Some(b.clone()),
                    Ok(false) => {}
                    Err(NoCopia::Miente(e)) => Self::mentira(&mut i.fuentes[j], e),
                    Err(NoCopia::Propio(e)) => {
                        // No se acusa a nadie ni se sigue con las demás: se reintenta luego.
                        eprintln!("lote {n}: fallo propio, se reintenta: {e}");
                        i.fallos_propios += 1;
                        i.ultimo_fallo_propio = Some(e);
                        return copiados;
                    }
                }
            }
            let Some(bueno) = bueno else {
                for (j, c) in copias.iter().enumerate() {
                    if let Copia::Falla(e) = c {
                        eprintln!("fuente {}: lote {n}: {e}", i.fuentes[j].url);
                    }
                }
                return copiados;
            };
            // Quien dio otro lote con ese número miente, aunque no se haya podido aplicar.
            for (j, c) in copias.iter().enumerate() {
                if let Copia::Bytes(b) = c
                    && *b != bueno
                {
                    Self::mentira(
                        &mut i.fuentes[j],
                        format!("da otro lote {n} distinto del verificado"),
                    );
                }
            }
            eprintln!("lote {n} copiado y verificado");
            copiados += 1;
        }
    }
}

type Servido = Arc<Espejo>;

fn responder(c: StatusCode, v: Value) -> Response {
    let mut r = (c, v.to_string()).into_response();
    r.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    r
}

async fn lote(State(s): State<Servido>, Ruta(n): Ruta<String>) -> Response {
    let Ok(_t) = s.turnos.try_acquire() else {
        return responder(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": "ocupado" }),
        );
    };
    let n: Option<u64> = (n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit()))
        .then(|| n.parse().ok())
        .flatten();
    let Some(n) = n else {
        return responder(
            StatusCode::BAD_REQUEST,
            json!({ "error": "número de lote inválido" }),
        );
    };
    match s.disco.lote(n) {
        Ok(Some(b)) => responder(
            StatusCode::OK,
            json!({ "numero": n, "hex": hex::encode(b) }),
        ),
        Ok(None) => responder(StatusCode::NOT_FOUND, json!({ "error": "no hay ese lote" })),
        Err(e) => {
            eprintln!("error: {e:#}");
            responder(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": "disco" }),
            )
        }
    }
}

async fn estado(State(s): State<Servido>) -> Response {
    let i = s.interno.lock().await;
    let fuentes: Vec<Value> = i
        .fuentes
        .iter()
        .map(
            |f| json!({ "url": f.url, "mentiras": f.mentiras, "ultima_mentira": f.ultima_mentira }),
        )
        .collect();
    responder(
        StatusCode::OK,
        json!({
            "red": "regtest",
            "lote": i.puente.ultimo().map(|e| e.numero),
            "raiz_estado": hex::encode(i.puente.estado().raiz().0),
            "fuentes": fuentes,
            "fallos_propios": i.fallos_propios,
            "ultimo_fallo_propio": i.ultimo_fallo_propio,
        }),
    )
}

/// Reconstruye su estado desde su propio disco, copia de sus fuentes cada `cada_s` y atiende.
pub async fn servir_espejo(cfg: ConfigEspejo) -> anyhow::Result<()> {
    let rpc = cfg.servidor.rpc()?;
    cfg.servidor.comprobar_nodo(&rpc).await?;
    let e = &cfg.e;
    let params = Parametros {
        federacion: leer_llaves(&e.federacion_llaves)?,
        k: e.k,
        consejo: leer_llaves(&e.consejo_llaves)?,
        k_consejo: e.k_consejo,
        t_r: e.t_r,
        t_d: e.t_d,
        c_dep: e.c_dep,
        cuenta_tarifas: h48(&e.cuenta_tarifas).context("cuenta_tarifas")?,
    };
    params.comprobar(&ChainParams::regtest())?;
    let inicial = outpoint(&e.puente_inicial).context("puente_inicial")?;
    let h = PorRpc(&rpc);
    let salida = h
        .salida(&inicial)
        .context("el nodo no conoce puente_inicial (¿falta txindex = true?)")?;
    ensure!(
        salida.commitment == params.compromiso_puente(),
        "puente_inicial no paga a la salida puente de estos parámetros"
    );
    let mut puente = Puente::nuevo(params, ChainParams::regtest(), (inicial, salida.value.0))?;
    let disco = Disco::abrir(&e.datos)?;
    // De a uno, sin tenerlos todos en memoria.
    disco.recorrer_lotes(|p, _| {
        puente.reaplicar(&p, &h).with_context(|| {
            format!(
                "el lote {} guardado no se puede volver a aplicar",
                p.lote.encabezado.numero
            )
        })?;
        Ok(())
    })?;
    eprintln!(
        "espejo: {} lotes cargados de su disco",
        puente.ultimo().map_or(0, |e| e.numero + 1)
    );
    let espejo = Arc::new(Espejo {
        rpc,
        disco,
        http: reqwest::Client::builder()
            .no_proxy()
            .timeout(ESPERA_FUENTE)
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        interno: Mutex::new(Interno {
            puente,
            fuentes: e
                .fuentes
                .iter()
                .map(|u| Fuente {
                    url: u.trim_end_matches('/').to_string(),
                    mentiras: 0,
                    ultima_mentira: None,
                })
                .collect(),
            fallos_propios: 0,
            ultimo_fallo_propio: None,
        }),
        turnos: Semaphore::new(A_LA_VEZ),
    });
    let cada = Duration::from_secs(e.cada_s);
    let s = espejo.clone();
    tokio::spawn(async move {
        loop {
            s.ronda().await;
            tokio::time::sleep(cada).await;
        }
    });
    let app = Router::new()
        .route("/estado", get(estado))
        .route("/lote/{n}", get(lote))
        .fallback(|| async { responder(StatusCode::NOT_FOUND, json!({ "error": "no existe" })) })
        .with_state(espejo)
        .layer(axum::middleware::map_response(|r| async {
            cabeceras(r, CSP)
        }));
    let escucha = tokio::net::TcpListener::bind(cfg.servidor.escuchar).await?;
    eprintln!(
        "AVISO: regtest.\nEspejo de la L2 en http://{}",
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

    fn base(red: &str, escuchar: &str, fuentes: &str) -> String {
        format!(
            "[servidor]\nred = '{red}'\nescuchar = '{escuchar}'\nrpc_usuario = 'e'\n\
             rpc_contrasena_archivo = 'c'\n[espejo]\ndatos = 'd'\nfederacion_llaves = 'f'\n\
             consejo_llaves = 'c'\nk = 11\nk_consejo = 5\nt_r = 40\nt_d = 60\n\
             cuenta_tarifas = '{}'\npuente_inicial = '{}:0'\nfuentes = [{fuentes}]\n",
            "aa".repeat(48),
            "bb".repeat(48)
        )
    }

    #[test]
    fn solo_regtest_loopback_y_fuentes_locales() {
        let bien = "'http://127.0.0.1:1', 'http://[::1]:2'";
        assert!(ConfigEspejo::de_texto(&base("regtest", "127.0.0.1:1", bien)).is_ok());
        for (red, escuchar, fuentes, dice) in [
            ("testnet", "127.0.0.1:1", bien, "solo funciona en regtest"),
            ("mainnet", "127.0.0.1:1", bien, ""),
            ("regtest", "0.0.0.0:1", bien, "no cifra"),
            ("regtest", "127.0.0.1:1", "", "falta alguna fuente"),
            (
                "regtest",
                "127.0.0.1:1",
                "'http://10.0.0.1:1'",
                "no es loopback",
            ),
            (
                "regtest",
                "127.0.0.1:1",
                "'http://127.0.0.1.otro:1'",
                "no es loopback",
            ),
            (
                "regtest",
                "127.0.0.1:1",
                "'http://127.0.0.1:1', 'http://127.0.0.1:1'",
                "repetida",
            ),
        ] {
            let e = format!(
                "{:#}",
                ConfigEspejo::de_texto(&base(red, escuchar, fuentes))
                    .err()
                    .unwrap()
            );
            assert!(e.contains(dice), "{e}");
        }
    }

    #[test]
    fn el_ejemplo_es_valido_con_sus_pendientes() {
        let ej = include_str!("../espejo.regtest.toml.example");
        let t = ej
            .replace(
                "cuenta_tarifas = \"PENDIENTE(usuario)\"",
                &format!("cuenta_tarifas = \"{}\"", "ab".repeat(48)),
            )
            .replace(
                "puente_inicial = \"PENDIENTE(usuario)\"",
                &format!("puente_inicial = \"{}:0\"", "cd".repeat(48)),
            );
        assert_eq!(ConfigEspejo::de_texto(&t).unwrap().e.cada_s, 10);
        // Sin cada_s, 10 s; con 0, no arranca.
        // Sin depender del fin de línea (en Windows el ejemplo puede tener CRLF).
        assert!(t.contains("cada_s = 10"));
        let sin = t.replace("cada_s = 10", "");
        assert_eq!(ConfigEspejo::de_texto(&sin).unwrap().e.cada_s, 10);
        let cero = t.replace("cada_s = 10", "cada_s = 0");
        assert!(ConfigEspejo::de_texto(&cero).is_err());
        assert!(ConfigEspejo::de_texto(ej).is_err());
    }
}
