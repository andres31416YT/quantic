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

pub mod disco;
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
    puente::{Deposito, Hechos, Parametros, Publicacion, Puente, PuenteError, minimo_retiro},
    tx::{Firmada, Tx},
};
use quantic_primitives::{Amount, Decodable, Encodable, Hash48, OutPoint, Transaction, TxOut};
use quantic_script::leaf::policy_key_hash;
use quantic_web::{Error, Servidor, ServidorToml, Visitantes, cabeceras};
use serde::Deserialize;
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

/// Sección `[l2]`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct L2Toml {
    datos: PathBuf,
    federacion_llaves: PathBuf,
    firmantes_archivo: PathBuf,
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
}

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

/// Lo que cambia con cada petición o lote.
struct Interno {
    puente: Puente,
    /// Los lotes publicados que todavía se pueden deshacer, para volver a mandarlos (ver
    /// [`Servicio::republicar`]). Los firmes salen: siguen en disco y en el estado.
    publicadas: Vec<Publicacion>,
    /// Las pendientes y el estado con ellas aplicadas (ver [`pendientes`]).
    pendientes: Pendientes,
    depositos: Vec<Deposito>,
    /// La punta de la cadena con la que se recalcularon las pendientes por última vez.
    punta: Option<String>,
}

/// El servicio.
pub struct Servicio {
    rpc: Rpc,
    disco: Disco,
    firmantes: Vec<hybrid::SecretKey>,
    interno: Mutex<Interno>,
    visitantes: Visitantes,
    turnos: Semaphore,
}

impl Servicio {
    fn hechos(&self) -> PorRpc<'_> {
        PorRpc(&self.rpc)
    }

    async fn tasa(&self) -> anyhow::Result<u64> {
        Cartera::tasa_minima(&self.rpc).await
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
                }
                Err(e) => return Err(e.into()),
            }
        };
        let firmas: Vec<_> = self
            .firmantes
            .iter()
            .map(|sk| prop.gasto.firmar(sk))
            .collect::<Result<_, _>>()?;
        let tx = prop.gasto.completar(&firmas)?;
        let publicacion = prop.publicacion(tx);
        let numero = publicacion.lote.encabezado.numero;
        // Primero al disco; después al nodo.
        self.disco.guardar_lote(numero, &publicacion)?;
        let txid = quantic_crypto::ids::txid(&publicacion.tx);
        i.puente = prop.siguiente().clone();
        i.publicadas.push(publicacion);
        let incluidas: Vec<Hash48> = prop.lote.txs.iter().map(Firmada::txid).collect();
        i.pendientes
            .retener(i.puente.estado(), |t| !incluidas.contains(&t.txid()));
        i.depositos.retain(|d| !barrer.contains(d));
        self.disco.guardar_pendientes(i.pendientes.lista())?;
        self.disco.guardar_depositos(&i.depositos)?;
        self.republicar(i).await;
        Ok(Some((numero, txid)))
    }
}

/// Lee la configuración, comprueba el nodo, reconstruye el estado desde el disco y atiende
/// hasta que se corte el proceso.
pub async fn servir(cfg: Config) -> anyhow::Result<()> {
    let rpc = cfg.servidor.rpc()?;
    cfg.servidor.comprobar_nodo(&rpc).await?;
    let l2 = &cfg.l2;
    let federacion = leer_llaves(&l2.federacion_llaves)?;
    let consejo = leer_llaves(&l2.consejo_llaves)?;
    let firmantes = leer_firmantes(&l2.firmantes_archivo)?;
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
    let miembros: Vec<Hash48> = params.federacion.iter().map(policy_key_hash).collect();
    let mut vistos = Vec::new();
    for sk in &firmantes {
        let kh = policy_key_hash(&sk.public());
        ensure!(
            miembros.contains(&kh) && !vistos.contains(&kh),
            "{}: una semilla no es de la federación o está repetida",
            l2.firmantes_archivo.display()
        );
        vistos.push(kh);
    }
    ensure!(
        firmantes.len() >= usize::from(l2.k),
        "hacen falta {} firmantes y el archivo trae {}",
        l2.k,
        firmantes.len()
    );
    let firmantes: Vec<_> = firmantes.into_iter().take(usize::from(l2.k)).collect();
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
    let publicadas = disco.lotes()?;
    for p in &publicadas {
        puente.reaplicar(p, &h).with_context(|| {
            format!(
                "el lote {} guardado no se puede volver a aplicar",
                p.lote.encabezado.numero
            )
        })?;
    }
    let (pendientes, fuera) = Pendientes::recalcular(puente.estado(), disco.pendientes()?);
    if fuera > 0 {
        eprintln!("{fuera} transacciones pendientes descartadas: ya no valen");
    }
    // El registro se reescribe al arrancar: sin la última entrada, si un corte la dejó a
    // medias, y sin las que ya no valen.
    disco.guardar_pendientes(pendientes.lista())?;
    let interno = Interno {
        puente,
        publicadas,
        pendientes,
        depositos: disco.depositos()?,
        punta: None,
    };
    eprintln!(
        "{} lotes cargados, {} transacciones pendientes, {} depósitos por barrer",
        interno.publicadas.len(),
        interno.pendientes.len(),
        interno.depositos.len()
    );
    let servicio = Arc::new(Servicio {
        rpc,
        disco,
        firmantes,
        interno: Mutex::new(interno),
        visitantes: Visitantes::new(&cfg.servidor),
        turnos: Semaphore::new(A_LA_VEZ),
    });
    {
        let mut i = servicio.interno.lock().await;
        servicio.republicar(&mut i).await;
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
            && monto < minimo_retiro(s.tasa().await.map_err(interno)?)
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
        let tasa = s.tasa().await.map_err(interno)?;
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
