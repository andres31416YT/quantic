//! Páginas: inicio, bloque, transacción y buscador. Cada petición cuenta para el límite de su IP,
//! espera un turno libre (si no hay, 503) y tiene un plazo total.
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use axum::{
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use quantic_consensus::{ChainParams, Network, emission::subsidy};
use quantic_crypto::ids;
use quantic_primitives::{
    Block, Decodable, Encodable, Hash48, Transaction,
    tx::{COMPROMISO_L2_BYTES, EXT_COMPROMISO_L2},
};
use quantic_wallet::address;
use quantic_web::Visitantes;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::{
    datos::{self, Firmas},
    html::{self, e, miles},
    nodo::{Fallo, Nodo},
};

/// Transacciones por página en la página de un bloque.
pub const POR_PAGINA: usize = 25;
/// Bloques en la lista del inicio.
pub const ULTIMOS: u64 = 10;
/// Transacciones previas que se piden para calcular una comisión; con más, no se calcula.
pub const MAX_PREVIAS: usize = 25;
/// Entradas o salidas que se listan de una transacción; las demás solo se cuentan.
pub const MAX_FILAS: usize = 200;
/// Bloques que se revisan en cada página de compromisos L2 (no hay un índice: se leen enteros).
pub const BLOQUES_L2: u64 = 20;
/// Largo máximo de una dirección (las de Quantic miden unos 85 caracteres).
pub const MAX_DIRECCION: usize = 120;
/// Largo máximo de lo que se escribe en el buscador.
pub const MAX_BUSQUEDA: usize = 200;
/// Plazo de una página entera, con todas sus consultas.
const PLAZO_PAGINA: Duration = Duration::from_secs(30);

/// La hoja de estilo: la única que hay, fija en el binario.
pub const ESTILO: &str = include_str!("../web/estilo.css");

/// Lo que comparten todas las peticiones.
pub struct Estado {
    /// El nodo.
    pub nodo: Nodo,
    /// Red del explorador (la misma que la del nodo: se comprueba al arrancar).
    pub params: ChainParams,
    /// Límite de peticiones por IP.
    pub visitantes: Visitantes,
    /// Páginas que se arman a la vez.
    pub turnos: Semaphore,
}

/// Lo que sale mal, con lo que se le dice al visitante (texto plano: se escapa al mostrarlo).
#[derive(Debug)]
pub enum Problema {
    /// Lo que pidió no tiene la forma de lo que se espera (400).
    Invalido(String),
    /// No existe, o este nodo no lo tiene (404).
    NoEncontrado(String),
    /// El nodo no contesta, o no con algo que se entienda (502).
    SinNodo,
}

impl From<Fallo> for Problema {
    fn from(f: Fallo) -> Self {
        match f {
            Fallo::Rechazo(_) => Self::NoEncontrado("El nodo no tiene ese dato.".into()),
            Fallo::SinNodo | Fallo::NoPermitido => Self::SinNodo,
        }
    }
}

/// Una página armada, o adónde ir.
pub enum Respuesta {
    /// Título y cuerpo (HTML).
    Pagina(String, String),
    /// Redirección (303) a una ruta de este sitio.
    Ir(String),
}

type Salida = Result<Respuesta, Problema>;

impl Estado {
    fn red(&self) -> &'static str {
        self.params.network.name()
    }

    fn html(&self, codigo: StatusCode, titulo: &str, cuerpo: &str) -> Response {
        let aviso = self.params.network != Network::Mainnet;
        (
            codigo,
            Html(html::pagina(self.red(), aviso, titulo, cuerpo)),
        )
            .into_response()
    }

    fn problema(&self, codigo: StatusCode, texto: &str) -> Response {
        let titulo = match codigo {
            StatusCode::BAD_REQUEST => "Búsqueda no válida",
            StatusCode::NOT_FOUND => "No encontrado",
            StatusCode::TOO_MANY_REQUESTS => "Demasiadas peticiones",
            _ => "No disponible",
        };
        self.html(
            codigo,
            titulo,
            &format!(
                "<p class=\"error\">{}</p>\n<p><a href=\"/\">Volver al inicio</a></p>\n",
                e(texto)
            ),
        )
    }

    /// Cuenta la petición, espera un turno y arma la respuesta con plazo.
    async fn atender(
        &self,
        par: SocketAddr,
        h: &HeaderMap,
        f: impl Future<Output = Salida>,
    ) -> Response {
        if let Err(err) = self.visitantes.contar(par, h) {
            return self.problema(err.0, err.1);
        }
        let Ok(_turno) = self.turnos.try_acquire() else {
            return self.problema(
                StatusCode::SERVICE_UNAVAILABLE,
                "El explorador está ocupado. Pruebe en un momento.",
            );
        };
        match tokio::time::timeout(PLAZO_PAGINA, f).await {
            Ok(Ok(Respuesta::Pagina(t, c))) => self.html(StatusCode::OK, &t, &c),
            Ok(Ok(Respuesta::Ir(ruta))) => Redirect::to(&ruta).into_response(),
            Ok(Err(Problema::Invalido(m))) => self.problema(StatusCode::BAD_REQUEST, &m),
            Ok(Err(Problema::NoEncontrado(m))) => self.problema(StatusCode::NOT_FOUND, &m),
            Ok(Err(Problema::SinNodo)) => self.problema(
                StatusCode::BAD_GATEWAY,
                "El nodo no responde. Pruebe más tarde.",
            ),
            Err(_) => self.problema(
                StatusCode::GATEWAY_TIMEOUT,
                "El nodo tardó demasiado en responder. Pruebe más tarde.",
            ),
        }
    }
}

type Peticion = (State<Arc<Estado>>, ConnectInfo<SocketAddr>, HeaderMap);

/// `GET /`
pub async fn inicio(
    State(s): State<Arc<Estado>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
) -> Response {
    s.atender(par, &h, pagina_inicio(&s)).await
}

/// Parámetros de la página de un bloque.
#[derive(Deserialize)]
pub struct ParamBloque {
    pagina: Option<String>,
}

/// `GET /bloque/{hash}?pagina=N`
pub async fn bloque(
    State(s): State<Arc<Estado>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Path(hash): Path<String>,
    Query(p): Query<ParamBloque>,
) -> Response {
    s.atender(par, &h, pagina_bloque(&s, &hash, p.pagina.as_deref()))
        .await
}

/// `GET /altura/{n}`: al bloque de esa altura en la cadena activa.
pub async fn altura(
    State(s): State<Arc<Estado>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Path(n): Path<String>,
) -> Response {
    s.atender(par, &h, async {
        let n = datos::es_altura(&n).ok_or_else(|| {
            Problema::Invalido("Una altura es un número entero, sin signo.".into())
        })?;
        ir_a_altura(&s, n).await
    })
    .await
}

/// `GET /direccion/{dirección}?pagina=N`
pub async fn direccion(
    State(s): State<Arc<Estado>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Path(d): Path<String>,
    Query(p): Query<ParamBloque>,
) -> Response {
    s.atender(par, &h, pagina_direccion(&s, &d, p.pagina.as_deref()))
        .await
}

/// Parámetros de la página de compromisos L2.
#[derive(Deserialize)]
pub struct ParamL2 {
    hasta: Option<String>,
}

/// `GET /l2?hasta=altura`
pub async fn l2(
    State(s): State<Arc<Estado>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Query(p): Query<ParamL2>,
) -> Response {
    s.atender(par, &h, pagina_l2(&s, p.hasta.as_deref())).await
}

/// Parámetros de la página de una transacción.
#[derive(Deserialize)]
pub struct ParamTx {
    bloque: Option<String>,
}

/// `GET /tx/{txid}?bloque=hash`
pub async fn tx(
    State(s): State<Arc<Estado>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Path(txid): Path<String>,
    Query(p): Query<ParamTx>,
) -> Response {
    s.atender(par, &h, pagina_tx(&s, &txid, p.bloque.as_deref()))
        .await
}

/// Parámetros del buscador.
#[derive(Deserialize)]
pub struct ParamBuscar {
    q: Option<String>,
}

/// `GET /buscar?q=…`
pub async fn buscar(
    State(s): State<Arc<Estado>>,
    ConnectInfo(par): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    Query(p): Query<ParamBuscar>,
) -> Response {
    s.atender(par, &h, busqueda(&s, p.q.as_deref().unwrap_or_default()))
        .await
}

/// `GET /estilo.css`
pub async fn estilo((State(s), ConnectInfo(par), h): Peticion) -> Response {
    if let Err(err) = s.visitantes.contar(par, &h) {
        return s.problema(err.0, err.1);
    }
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], ESTILO).into_response()
}

/// Cualquier otra ruta.
pub async fn otra((State(s), ConnectInfo(par), h): Peticion) -> Response {
    s.atender(par, &h, async {
        Err(Problema::NoEncontrado("Esa página no existe.".into()))
    })
    .await
}

/// Un hash que dio el nodo, comprobado antes de ponerlo en una ruta.
fn hash_del_nodo(v: &Value) -> Result<String, Problema> {
    v.as_str().and_then(datos::es_hash).ok_or(Problema::SinNodo)
}

fn bits(v: &Value) -> Option<u32> {
    v["bits"]
        .as_str()
        .and_then(|b| u32::from_str_radix(b, 16).ok())
}

fn num(v: &Value) -> String {
    v.as_u64().map_or_else(|| "—".into(), miles)
}

fn dificultad(s: &Estado, bits: Option<u32>) -> String {
    match bits {
        None => "—".into(),
        Some(b) => {
            let d = datos::dificultad(b, s.params.pow_limit_bits);
            if d >= 1e6 {
                format!("{d:.3e}")
            } else {
                format!("{d:.3}")
            }
        }
    }
}

fn suma(valores: impl Iterator<Item = u64>) -> u64 {
    valores.fold(0, u64::saturating_add)
}

fn firmas_tx(t: &Transaction) -> Firmas {
    let mut f = Firmas::default();
    for i in &t.inputs {
        f += datos::firmas(&i.witness.0);
    }
    f
}

fn tabla_firmas(f: &Firmas, tamano: usize) -> String {
    let parte = |n: usize| {
        if tamano == 0 {
            String::new()
        } else {
            format!(" ({:.1} %)", n as f64 * 100.0 / tamano as f64)
        }
    };
    let mut t = String::from("<table class=\"datos\">\n");
    for (nombre, n) in [
        ("Firmas Schnorr", f.schnorr),
        ("Firmas ML-DSA-87", f.mldsa),
        ("Firmas SLH-DSA (recuperación)", f.slhdsa),
        ("Resto del testigo (hojas, llaves, pruebas)", f.resto),
    ] {
        t += &html::fila(nombre, &format!("{} bytes{}", miles(n as u64), parte(n)));
    }
    t += "</table>\n<p class=\"nota\">Bytes de datos del testigo, sin los prefijos de longitud. \
          El porcentaje es sobre el tamaño total.</p>\n";
    t
}

async fn ir_a_altura(s: &Estado, n: u64) -> Salida {
    match s.nodo.llamar("getblockhash", vec![json!(n)]).await {
        Ok(v) => Ok(Respuesta::Ir(format!("/bloque/{}", hash_del_nodo(&v)?))),
        Err(Fallo::Rechazo(_)) => Err(Problema::NoEncontrado(format!(
            "No hay ningún bloque en la altura {n}: la cadena activa no llega tan lejos."
        ))),
        Err(f) => Err(f.into()),
    }
}

async fn pagina_inicio(s: &Estado) -> Salida {
    let info = s.nodo.llamar("getblockchaininfo", vec![]).await?;
    let mp = s.nodo.llamar("getmempoolinfo", vec![]).await?;
    let idx = s.nodo.llamar("getindexinfo", vec![]).await?;
    let Some(punta) = info["blocks"].as_u64() else {
        return Ok(Respuesta::Pagina(
            "Inicio".into(),
            "<p>La red no tiene bloques todavía.</p>\n".into(),
        ));
    };
    let mut filas = String::new();
    let mut bits_punta = None;
    for h in (punta.saturating_sub(ULTIMOS - 1)..=punta).rev() {
        // Si una reorganización acorta la cadena en medio, la lista termina ahí.
        let hash = match s.nodo.llamar("getblockhash", vec![json!(h)]).await {
            Ok(v) => hash_del_nodo(&v)?,
            Err(Fallo::Rechazo(_)) => break,
            Err(f) => return Err(f.into()),
        };
        let b = match s.nodo.llamar("getblockheader", vec![json!(hash)]).await {
            Ok(b) => b,
            Err(Fallo::Rechazo(_)) => break,
            Err(f) => return Err(f.into()),
        };
        if bits_punta.is_none() {
            bits_punta = bits(&b);
        }
        filas += &format!(
            "<tr><td><a href=\"/altura/{h}\">{}</a></td><td>{}</td><td>{}</td></tr>\n",
            miles(h),
            html::bloque(&hash),
            e(&b["time"].as_u64().map_or_else(|| "—".into(), datos::fecha)),
        );
    }
    let txindex = idx.get("txindex").is_some();
    let mut c = String::from("<table class=\"datos\">\n");
    c += &html::fila("Red", &e(s.red()));
    c += &html::fila("Altura", &num(&info["blocks"]));
    c += &html::fila("Dificultad", &e(&dificultad(s, bits_punta)));
    c += &html::fila(
        "Tarifa base del próximo bloque",
        &format!("{} quanta/vB", num(&info["base_fee"])),
    );
    c += &html::fila(
        "Transacciones pendientes",
        &format!("{} ({} bytes)", num(&mp["size"]), num(&mp["bytes"])),
    );
    c += &html::fila(
        "Índice de transacciones",
        if txindex {
            "sí"
        } else {
            "no: una transacción confirmada solo se encuentra desde la página de su bloque"
        },
    );
    c += "</table>\n<h2>Últimos bloques</h2>\n<table class=\"lista\">\n<thead><tr><th>Altura</th>\
          <th>Hash</th><th>Hora</th></tr></thead>\n<tbody>\n";
    c += &filas;
    c += "</tbody>\n</table>\n";
    Ok(Respuesta::Pagina("Inicio".into(), c))
}

async fn pagina_bloque(s: &Estado, hash: &str, pagina: Option<&str>) -> Salida {
    let hash = datos::es_hash(hash).ok_or_else(|| {
        Problema::Invalido("Un hash de bloque tiene 96 caracteres hexadecimales.".into())
    })?;
    let pedida = match pagina {
        None => 1,
        Some(t) => datos::es_altura(t)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| Problema::Invalido("Número de página no válido.".into()))?,
    };
    let v = match s.nodo.llamar("getblock", vec![json!(hash), json!(1)]).await {
        Ok(v) => v,
        Err(Fallo::Rechazo(m)) => {
            return Err(Problema::NoEncontrado(
                if m.contains("podado") {
                    "Este nodo ya no guarda ese bloque: lo borró al podar."
                } else if m.contains("encabezado") {
                    "Este nodo solo tiene el encabezado de ese bloque."
                } else {
                    "No hay ningún bloque con ese hash."
                }
                .into(),
            ));
        }
        Err(f) => return Err(f.into()),
    };
    let crudo = s
        .nodo
        .llamar("getblock", vec![json!(hash), json!(0)])
        .await?;
    let b = crudo
        .as_str()
        .and_then(|h| hex::decode(h).ok())
        .and_then(|b| Block::from_bytes(&b).ok())
        .ok_or(Problema::SinNodo)?;
    let (desde, hasta, paginas) = datos::pagina(b.txs.len(), POR_PAGINA, pedida)
        .ok_or_else(|| Problema::NoEncontrado("Ese bloque no tiene esa página.".into()))?;
    let altura = v["height"].as_u64().unwrap_or_default();

    let mut c = String::from("<table class=\"datos\">\n");
    c += &html::fila(
        "Altura",
        &format!("<a href=\"/altura/{altura}\">{}</a>", miles(altura)),
    );
    c += &html::fila("Hash", &format!("<span class=\"h\">{}</span>", e(&hash)));
    c += &html::fila(
        "Confirmaciones",
        &match v["confirmations"].as_i64() {
            Some(n) if n >= 0 => miles(n.unsigned_abs()),
            _ => "<strong class=\"fuera\">Ninguna: este bloque no está en la cadena activa.</strong> \
                  Quedó fuera en una reorganización, o es de una rama que perdió."
                .into(),
        },
    );
    if altura > 0
        && let Some(p) = v["previousblockhash"].as_str().and_then(datos::es_hash)
    {
        c += &html::fila("Bloque anterior", &html::bloque(&p));
    }
    if let Some(n) = v["nextblockhash"].as_str().and_then(datos::es_hash) {
        c += &html::fila("Bloque siguiente", &html::bloque(&n));
    }
    c += &html::fila("Hora", &e(&datos::fecha(b.header.time)));
    c += &html::fila("Versión", &format!("0x{:08x}", b.header.version));
    c += &html::fila("Bits", &format!("{:08x}", b.header.bits));
    c += &html::fila("Dificultad", &e(&dificultad(s, Some(b.header.bits))));
    c += &html::fila("Nonce", &b.header.nonce.to_string());
    c += &html::fila(
        "Raíz de Merkle",
        &format!(
            "<span class=\"h\">{}</span>",
            e(&b.header.merkle_root.to_string())
        ),
    );
    c += &html::fila(
        "Raíz de testigos",
        &format!(
            "<span class=\"h\">{}</span>",
            e(&b.header.witness_root.to_string())
        ),
    );
    c += &html::fila(
        "Trabajo acumulado",
        &format!(
            "<span class=\"h\">{}</span>",
            e(v["chainwork"].as_str().unwrap_or("—"))
        ),
    );
    c += &html::fila("Tamaño", &format!("{} bytes", num(&v["size"])));
    c += &html::fila(
        "Peso",
        &format!("{} vB (bytes base + testigo ÷ 4)", num(&v["vsize"])),
    );
    c += &html::fila("Transacciones", &miles(b.txs.len() as u64));
    c += "</table>\n";

    // Comisiones: lo que cobró la coinbase menos el subsidio son las propinas. La parte quemada
    // (tarifa base · vsize) no se puede saber sin la tarifa base de ese bloque, que el RPC no da.
    let pagado = suma(
        b.txs
            .first()
            .into_iter()
            .flat_map(|t| t.outputs.iter().map(|o| o.value.0)),
    );
    let sub = subsidy(altura);
    c += "<h2>Comisiones</h2>\n<table class=\"datos\">\n";
    c += &html::fila("Cobrado por la coinbase", &e(&html::qtic(pagado)));
    c += &html::fila("Subsidio de la altura", &e(&html::qtic(sub)));
    c += &html::fila(
        "Propinas cobradas",
        &e(&html::qtic(pagado.saturating_sub(sub))),
    );
    c += &html::fila(
        "Quemado (tarifa base × vsize)",
        "no disponible: el nodo no da la tarifa base de un bloque pasado",
    );
    c += "</table>\n";

    c += "<h2>Minería fusionada (AuxPoW)</h2>\n";
    match &b.aux_pow {
        None => {
            c += "<p>Este bloque no usa minería fusionada: la prueba de trabajo está en su propio \
                  encabezado.</p>\n";
        }
        Some(a) => {
            let f = datos::fusionada(a);
            c += "<table class=\"datos\">\n";
            c += &html::fila(
                "Bloque de Bitcoin",
                &format!("<span class=\"h\">{}</span>", e(&f.hash_bitcoin)),
            );
            c += &html::fila(
                "Su bloque anterior",
                &format!("<span class=\"h\">{}</span>", e(&f.anterior)),
            );
            c += &html::fila(
                "Su raíz de Merkle",
                &format!("<span class=\"h\">{}</span>", e(&f.merkle)),
            );
            c += &html::fila("Su hora", &e(&datos::fecha(u64::from(f.tiempo))));
            c += &html::fila("Su versión", &format!("0x{:08x}", f.version));
            c += &html::fila("Sus bits", &format!("{:08x}", f.bits));
            c += &html::fila("Su nonce", &f.nonce.to_string());
            c += &html::fila(
                "Coinbase de Bitcoin",
                &format!("{} bytes", miles(f.bytes_coinbase as u64)),
            );
            c += &html::fila(
                "Rama de Merkle de la coinbase",
                &format!("{} niveles", f.niveles),
            );
            c += "</table>\n<p class=\"nota\">El explorador no consulta Bitcoin: estos datos \
                  salen de la prueba guardada en el bloque.</p>\n";
        }
    }

    let mut total = Firmas::default();
    for t in &b.txs {
        total += firmas_tx(t);
    }
    c += "<h2>Firmas del bloque</h2>\n";
    c += &tabla_firmas(&total, v["size"].as_u64().unwrap_or_default() as usize);

    c += &format!(
        "<h2>Transacciones</h2>\n<p>Página {pedida} de {paginas}.</p>\n<table class=\"lista\">\n\
         <thead><tr><th>#</th><th>Txid</th><th>Entradas</th><th>Salidas</th>\
         <th>Valor de las salidas</th><th>Tamaño</th><th>Schnorr</th><th>ML-DSA-87</th></tr></thead>\n<tbody>\n"
    );
    for (i, t) in b.txs.iter().enumerate().take(hasta).skip(desde) {
        let f = firmas_tx(t);
        c += &format!(
            "<tr><td>{i}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{} B</td><td>{} B</td>\
             <td>{} B</td></tr>\n",
            html::tx(&ids::txid(t).to_string(), Some(&hash)),
            if t.is_coinbase() {
                "coinbase".into()
            } else {
                miles(t.inputs.len() as u64)
            },
            miles(t.outputs.len() as u64),
            e(&html::qtic(suma(t.outputs.iter().map(|o| o.value.0)))),
            miles(t.to_bytes().len() as u64),
            miles(f.schnorr as u64),
            miles(f.mldsa as u64),
        );
    }
    c += "</tbody>\n</table>\n";
    c += &navegacion(&format!("/bloque/{hash}"), pedida, paginas);
    Ok(Respuesta::Pagina(format!("Bloque {}", miles(altura)), c))
}

/// Enlaces a la página anterior y a la siguiente de `base` (una ruta de este sitio).
fn navegacion(base: &str, pedida: usize, paginas: usize) -> String {
    let mut n = String::from("<nav class=\"paginas\">");
    if pedida > 1 {
        n += &format!(
            "<a href=\"{}?pagina={}\">← Anterior</a> ",
            e(base),
            pedida - 1
        );
    }
    if pedida < paginas {
        n += &format!(
            "<a href=\"{}?pagina={}\">Siguiente →</a>",
            e(base),
            pedida + 1
        );
    }
    n += "</nav>\n";
    n
}

/// La comisión de una transacción.
enum Comision {
    Coinbase,
    Valor(u64),
    Demasiadas(usize),
    NoDisponible,
}

/// Comisión y valor de cada entrada, con las transacciones que gasta. Se piden al nodo sin decir
/// el bloque: hace falta que estén en la mempool o que el nodo tenga `txindex`.
async fn comision(s: &Estado, t: &Transaction) -> Result<(Comision, Vec<Option<u64>>), Problema> {
    let sin = vec![None; t.inputs.len()];
    if t.is_coinbase() {
        return Ok((Comision::Coinbase, sin));
    }
    let previas: BTreeSet<Hash48> = t.inputs.iter().map(|i| i.prevout.txid).collect();
    if previas.len() > MAX_PREVIAS {
        return Ok((Comision::Demasiadas(previas.len()), sin));
    }
    let mut txs = BTreeMap::new();
    for id in previas {
        let v = match s
            .nodo
            .llamar(
                "getrawtransaction",
                vec![json!(id.to_string()), json!(true)],
            )
            .await
        {
            Ok(v) => v,
            Err(Fallo::Rechazo(_)) => return Ok((Comision::NoDisponible, sin)),
            Err(f) => return Err(f.into()),
        };
        let p = v["hex"]
            .as_str()
            .and_then(|h| hex::decode(h).ok())
            .and_then(|b| Transaction::from_bytes(&b).ok())
            .ok_or(Problema::SinNodo)?;
        txs.insert(id, p);
    }
    let valores: Vec<Option<u64>> = t
        .inputs
        .iter()
        .map(|i| {
            txs.get(&i.prevout.txid)
                .and_then(|p| p.outputs.get(i.prevout.vout as usize))
                .map(|o| o.value.0)
        })
        .collect();
    let comision = match valores.iter().copied().collect::<Option<Vec<u64>>>() {
        Some(v) => suma(v.into_iter())
            .checked_sub(suma(t.outputs.iter().map(|o| o.value.0)))
            .map_or(Comision::NoDisponible, Comision::Valor),
        None => Comision::NoDisponible,
    };
    Ok((comision, valores))
}

async fn pagina_tx(s: &Estado, txid: &str, en: Option<&str>) -> Salida {
    let txid = datos::es_hash(txid)
        .ok_or_else(|| Problema::Invalido("Un txid tiene 96 caracteres hexadecimales.".into()))?;
    let en = match en {
        None => None,
        Some(b) => Some(datos::es_hash(b).ok_or_else(|| {
            Problema::Invalido("El bloque indicado no es un hash válido.".into())
        })?),
    };
    let mut params = vec![json!(txid), json!(true)];
    if let Some(b) = &en {
        params.push(json!(b));
    }
    let v = match s.nodo.llamar("getrawtransaction", params).await {
        Ok(v) => v,
        Err(Fallo::Rechazo(m)) => {
            let txindex = s
                .nodo
                .llamar("getindexinfo", vec![])
                .await?
                .get("txindex")
                .is_some();
            return Err(Problema::NoEncontrado(
                if m.contains("podado") {
                    "Este nodo ya no guarda el bloque de esa transacción: lo borró al podar."
                } else if en.is_some() {
                    "Esa transacción no está en ese bloque."
                } else if !txindex {
                    "No está en la mempool. Este nodo no tiene índice de transacciones (txindex), \
                     así que una transacción confirmada solo se encuentra desde la página de su bloque."
                } else {
                    "No hay ninguna transacción con ese txid en la mempool ni en la cadena activa."
                }
                .into(),
            ));
        }
        Err(f) => return Err(f.into()),
    };
    let t = v["hex"]
        .as_str()
        .and_then(|h| hex::decode(h).ok())
        .and_then(|b| Transaction::from_bytes(&b).ok())
        .filter(|t| ids::txid(t).to_string() == txid)
        .ok_or(Problema::SinNodo)?;
    let (com, valores) = comision(s, &t).await?;
    let tamano = t.to_bytes().len();
    let vsize = t.vsize();

    let mut c = String::from("<table class=\"datos\">\n");
    c += &html::fila("Txid", &format!("<span class=\"h\">{}</span>", e(&txid)));
    c += &html::fila(
        "Wtxid",
        &format!(
            "<span class=\"h\">{}</span>",
            e(&ids::wtxid(&t).to_string())
        ),
    );
    let estado = if v["in_mempool"] == json!(true) {
        "En la mempool: todavía sin confirmar.".to_string()
    } else {
        match (
            v["confirmations"].as_u64(),
            v["blockhash"].as_str().and_then(datos::es_hash),
        ) {
            (Some(n), Some(b)) if n > 0 => {
                format!("{} en el bloque {}", miles(n), html::bloque(&b))
            }
            (_, Some(b)) => format!(
                "<strong class=\"fuera\">Ninguna: su bloque no está en la cadena activa.</strong> \
                 Bloque {}",
                html::bloque(&b)
            ),
            _ => "—".into(),
        }
    };
    c += &html::fila("Confirmaciones", &estado);
    c += &html::fila("Tamaño", &format!("{} bytes", miles(tamano as u64)));
    c += &html::fila(
        "Peso",
        &format!("{} vB (bytes base + testigo ÷ 4)", miles(vsize as u64)),
    );
    c += &html::fila(
        "Comisión",
        &match com {
            Comision::Coinbase => "ninguna: es la coinbase, crea las monedas del bloque".into(),
            Comision::Valor(f) => format!(
                "{} ({} quanta/vB)",
                e(&html::qtic(f)),
                miles(f / (vsize as u64).max(1))
            ),
            Comision::Demasiadas(n) => format!(
                "no calculada: gasta salidas de {n} transacciones (el tope es {MAX_PREVIAS})"
            ),
            Comision::NoDisponible => "no disponible: el nodo no encuentra las transacciones \
                                       que gasta (hace falta txindex)"
                .into(),
        },
    );
    c += &html::fila("Versión", &t.version.to_string());
    c += &html::fila("Bloqueo (lock_time)", &t.lock_time.to_string());
    c += "</table>\n<h2>Firmas</h2>\n";
    c += &tabla_firmas(&firmas_tx(&t), tamano);

    c += &format!(
        "<h2>Entradas ({})</h2>\n<table class=\"lista\">\n<thead><tr><th>#</th><th>Gasta</th>\
         <th>Valor</th><th>Schnorr</th><th>ML-DSA-87</th><th>Resto del testigo</th></tr></thead>\n<tbody>\n",
        miles(t.inputs.len() as u64)
    );
    for (n, i) in t.inputs.iter().enumerate().take(MAX_FILAS) {
        let f = datos::firmas(&i.witness.0);
        let gasta = if i.prevout.is_null() {
            "Coinbase: monedas nuevas".to_string()
        } else {
            format!(
                "{}:{}",
                html::tx(&i.prevout.txid.to_string(), None),
                i.prevout.vout
            )
        };
        let valor = valores
            .get(n)
            .copied()
            .flatten()
            .map_or_else(|| "—".into(), |q| e(&html::qtic(q)));
        c += &format!(
            "<tr><td>{n}</td><td>{gasta}</td><td>{valor}</td><td>{} B</td><td>{} B</td>\
             <td>{} B</td></tr>\n",
            miles(f.schnorr as u64),
            miles(f.mldsa as u64),
            miles((f.slhdsa + f.resto) as u64),
        );
    }
    c += "</tbody>\n</table>\n";
    c += &mas(t.inputs.len());

    c += &format!(
        "<h2>Salidas ({})</h2>\n<table class=\"lista\">\n<thead><tr><th>#</th><th>Valor</th>\
         <th>Dirección</th></tr></thead>\n<tbody>\n",
        miles(t.outputs.len() as u64)
    );
    for (n, o) in t.outputs.iter().enumerate().take(MAX_FILAS) {
        let destino = if o.value.0 == 0 {
            format!(
                "compromiso (valor 0): <span class=\"h\">{}</span>",
                e(&o.commitment.to_string())
            )
        } else {
            match address::encode(s.params.hrp, &o.commitment) {
                Some(d) => html::direccion(&d),
                None => format!("<span class=\"h\">{}</span>", e(&o.commitment.to_string())),
            }
        };
        c += &format!(
            "<tr><td>{n}</td><td>{}</td><td>{destino}</td></tr>\n",
            e(&html::qtic(o.value.0))
        );
    }
    c += "</tbody>\n</table>\n";
    c += &mas(t.outputs.len());

    if !t.extensions.is_empty() {
        c += "<h2>Extensiones</h2>\n<table class=\"lista\">\n<thead><tr><th>Clase</th>\
              <th>Bytes</th><th>Datos</th></tr></thead>\n<tbody>\n";
        for x in &t.extensions {
            c += &format!(
                "<tr><td>0x{:04x}</td><td>{}</td><td><span class=\"h\">{}</span></td></tr>\n",
                x.kind,
                x.data.len(),
                e(&hex::encode(&x.data))
            );
        }
        c += "</tbody>\n</table>\n";
    }
    Ok(Respuesta::Pagina("Transacción".into(), c))
}

fn mas(n: usize) -> String {
    if n > MAX_FILAS {
        format!(
            "<p class=\"nota\">Se muestran las primeras {MAX_FILAS} de {}.</p>\n",
            miles(n as u64)
        )
    } else {
        String::new()
    }
}

async fn busqueda(s: &Estado, q: &str) -> Salida {
    let q = q.trim();
    if q.is_empty() {
        return Ok(Respuesta::Ir("/".into()));
    }
    if q.len() > MAX_BUSQUEDA {
        return Err(Problema::Invalido(format!(
            "La búsqueda es demasiado larga (más de {MAX_BUSQUEDA} caracteres)."
        )));
    }
    if let Some(n) = datos::es_altura(q) {
        return ir_a_altura(s, n).await;
    }
    if let Some(hash) = datos::es_hash(q) {
        return match s.nodo.llamar("getblockheader", vec![json!(hash)]).await {
            Ok(_) => Ok(Respuesta::Ir(format!("/bloque/{hash}"))),
            Err(Fallo::Rechazo(_)) => Ok(Respuesta::Ir(format!("/tx/{hash}"))),
            Err(f) => Err(f.into()),
        };
    }
    if q.len() <= MAX_DIRECCION && address::decode(s.params.hrp, q).is_some() {
        return Ok(Respuesta::Ir(format!("/direccion/{q}")));
    }
    if let Some(r) = otra_red(s, q) {
        return Err(Problema::Invalido(format!(
            "Esa dirección es de {r}, y este explorador es de {}.",
            s.red()
        )));
    }
    Err(Problema::Invalido(format!(
        "«{q}» no es una altura, un hash de bloque, un txid ni una dirección. Un hash o un txid \
         tiene 96 caracteres hexadecimales."
    )))
}

/// Si `d` es una dirección válida de otra red, cuál.
fn otra_red(s: &Estado, d: &str) -> Option<&'static str> {
    [Network::Mainnet, Network::Testnet, Network::Regtest]
        .into_iter()
        .filter(|n| *n != s.params.network)
        .find(|n| address::decode(ChainParams::for_network(*n).hrp, d).is_some())
        .map(Network::name)
}

async fn pagina_direccion(s: &Estado, d: &str, pagina: Option<&str>) -> Salida {
    if d.len() > MAX_DIRECCION || address::decode(s.params.hrp, d).is_none() {
        return Err(Problema::Invalido(match otra_red(s, d) {
            Some(r) => format!(
                "Esa dirección es de {r}, y este explorador es de {}.",
                s.red()
            ),
            None => "No es una dirección válida de esta red.".into(),
        }));
    }
    let pedida = match pagina {
        None => 1,
        Some(t) => datos::es_altura(t)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| Problema::Invalido("Número de página no válido.".into()))?,
    };
    let mut c = String::from("<table class=\"datos\">\n");
    c += &html::fila("Dirección", &format!("<span class=\"h\">{}</span>", e(d)));
    let idx = s.nodo.llamar("getindexinfo", vec![]).await?;
    if idx.get("addrindex").is_none() {
        c += "</table>\n<p class=\"aviso\" role=\"note\"><strong>Este nodo no tiene índice de \
              direcciones (addrindex)</strong>, así que no puede dar el saldo ni el historial de \
              una dirección. Quien administra el explorador puede encenderlo en el nodo con \
              <code>addrindex = true</code>.</p>\n";
        return Ok(Respuesta::Pagina("Dirección".into(), c));
    }
    let saldo = s.nodo.llamar("getaddressbalance", vec![json!([d])]).await?;
    let lista = s.nodo.llamar("getaddresstxids", vec![json!([d])]).await?;
    let mut txids: Vec<String> = lista
        .as_array()
        .ok_or(Problema::SinNodo)?
        .iter()
        .map(hash_del_nodo)
        .collect::<Result<_, _>>()?;
    // Lo más reciente primero.
    txids.reverse();
    let (desde, hasta, paginas) = datos::pagina(txids.len(), POR_PAGINA, pedida)
        .ok_or_else(|| Problema::NoEncontrado("Esa dirección no tiene esa página.".into()))?;
    let monto = |k: &str| {
        saldo[k]
            .as_u64()
            .map_or_else(|| "—".into(), |q| e(&html::qtic(q)))
    };
    c += &html::fila("Saldo confirmado", &monto("balance"));
    c += &html::fila("De él, coinbase sin madurar", &monto("immature"));
    c += &html::fila("Total recibido", &monto("received"));
    c += &html::fila("Transacciones", &miles(txids.len() as u64));
    c += &html::fila("Hasta la altura", &num(&saldo["height"]));
    c += "</table>\n<p class=\"nota\">Solo lo confirmado en la cadena activa: lo que está en la \
          mempool todavía no cuenta.</p>\n";
    c += &format!(
        "<h2>Historial</h2>\n<p>Página {pedida} de {paginas}, lo más reciente primero.</p>\n\
         <table class=\"lista\">\n<thead><tr><th>Txid</th></tr></thead>\n<tbody>\n"
    );
    for t in &txids[desde..hasta] {
        c += &format!("<tr><td>{}</td></tr>\n", html::tx(t, None));
    }
    c += "</tbody>\n</table>\n";
    c += &navegacion(&format!("/direccion/{d}"), pedida, paginas);
    Ok(Respuesta::Pagina("Dirección".into(), c))
}

async fn pagina_l2(s: &Estado, hasta: Option<&str>) -> Salida {
    let info = s.nodo.llamar("getblockchaininfo", vec![]).await?;
    let Some(punta) = info["blocks"].as_u64() else {
        return Ok(Respuesta::Pagina(
            "Compromisos L2".into(),
            "<p>La red no tiene bloques todavía.</p>\n".into(),
        ));
    };
    let hasta = match hasta {
        None => punta,
        Some(t) => datos::es_altura(t)
            .ok_or_else(|| Problema::Invalido("Una altura es un número entero, sin signo.".into()))?
            .min(punta),
    };
    let desde = hasta.saturating_sub(BLOQUES_L2 - 1);
    let mut filas = String::new();
    for h in (desde..=hasta).rev() {
        // Si una reorganización acorta la cadena en medio, esa altura ya no está.
        let hash = match s.nodo.llamar("getblockhash", vec![json!(h)]).await {
            Ok(v) => hash_del_nodo(&v)?,
            Err(Fallo::Rechazo(_)) => continue,
            Err(f) => return Err(f.into()),
        };
        let crudo = s
            .nodo
            .llamar("getblock", vec![json!(hash), json!(0)])
            .await?;
        let b = crudo
            .as_str()
            .and_then(|x| hex::decode(x).ok())
            .and_then(|x| Block::from_bytes(&x).ok())
            .ok_or(Problema::SinNodo)?;
        for t in &b.txs {
            for x in t.extensions.iter().filter(|x| x.kind == EXT_COMPROMISO_L2) {
                let raiz = if x.data.len() == COMPROMISO_L2_BYTES {
                    format!("<span class=\"h\">{}</span>", e(&hex::encode(&x.data)))
                } else {
                    format!(
                        "largo no estándar ({} bytes): no es un compromiso válido",
                        x.data.len()
                    )
                };
                filas += &format!(
                    "<tr><td><a href=\"/altura/{h}\">{}</a></td><td>{raiz}</td><td>{}</td>\
                     <td>{}</td></tr>\n",
                    miles(h),
                    html::bloque(&hash),
                    html::tx(&ids::txid(t).to_string(), Some(&hash)),
                );
            }
        }
    }
    let mut c = String::from(
        "<p class=\"aviso\" role=\"note\">Una L2 publica aquí la raíz de cada lote, en una \
         extensión de clase 0x0002 (QIP-0003). <strong>El explorador solo ve esa raíz</strong>: \
         no ve las transacciones de la L2 ni puede saber si el lote es válido. El consenso de \
         Quantic tampoco lo comprueba.</p>\n",
    );
    c += &format!("<h2>Bloques {} a {}</h2>\n", miles(desde), miles(hasta));
    if filas.is_empty() {
        c += "<p>Ningún compromiso L2 en estos bloques.</p>\n";
    } else {
        c += "<table class=\"lista\">\n<thead><tr><th>Altura</th><th>Raíz publicada</th>\
              <th>Bloque</th><th>Transacción</th></tr></thead>\n<tbody>\n";
        c += &filas;
        c += "</tbody>\n</table>\n";
    }
    c += "<nav class=\"paginas\">";
    if hasta < punta {
        c += &format!(
            "<a href=\"/l2?hasta={}\">← Más recientes</a> ",
            hasta.saturating_add(BLOQUES_L2).min(punta)
        );
    }
    if desde > 0 {
        c += &format!("<a href=\"/l2?hasta={}\">Anteriores →</a>", desde - 1);
    }
    c += "</nav>\n";
    Ok(Respuesta::Pagina("Compromisos L2".into(), c))
}
