//! Servidor web y envío.
use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex as MutexStd, MutexGuard, PoisonError},
    time::Duration,
};

use anyhow::ensure;
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use quantic_cli::{
    cartera::{self, Cartera, TASA_MAXIMA_POR_DEFECTO},
    monto::format_qtic,
    rpc::Rpc,
};
use quantic_consensus::Network;
use quantic_primitives::Hash48;
use quantic_web::{Error, Visitantes, ahora, cabeceras};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore};

use crate::{
    config::Config,
    limites::{Limites, Rechazo, Topes},
    reto::Retos,
};

/// Métodos del RPC que usa el faucet: los de su `rpcwhitelist`.
pub const METODOS: [&str; 6] = [
    "getblockchaininfo",
    "getmempoolinfo",
    "estimatefee",
    "scanutxos",
    "scanhistory",
    "sendrawtransaction",
];
/// Envíos en curso o en espera; más, 503.
const COLA: usize = 8;
/// Tope de un envío entero.
const PLAZO: Duration = Duration::from_secs(60);
const CSP: &str = "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self'; \
                   connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

struct Caja {
    cartera: Cartera,
    limites: Limites,
}

struct Faucet {
    cfg: Config,
    rpc: Rpc,
    // Un envío a la vez: los topes y las monedas se miran y se usan sin nadie en medio.
    caja: Mutex<Caja>,
    retos: MutexStd<Retos>,
    visitantes: Visitantes,
    cola: Semaphore,
    // Copia de la sal para no esperar a un envío solo por saber quién pide.
    seudonimo: Box<dyn Fn(IpAddr) -> String + Send + Sync>,
}

fn abrir<T>(m: &MutexStd<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

const NO_AHORA: Error = Error(
    StatusCode::SERVICE_UNAVAILABLE,
    "El faucet no puede enviar ahora. Pruebe más tarde.",
);

impl Faucet {
    /// Quién pide, como seudónimo, después de contar su petición.
    fn visitante(&self, par: SocketAddr, h: &HeaderMap) -> Result<String, Error> {
        Ok((self.seudonimo)(self.visitantes.contar(par, h)?))
    }

    /// Reserva, arma, difunde. Solo se deshace la reserva si la tx seguro no salió.
    async fn enviar(&self, quien: &str, destino: &str, c: &Hash48) -> Result<String, Error> {
        let mut caja = self.caja.lock().await;
        let Caja { cartera, limites } = &mut *caja;
        let reserva = match limites.reservar(ahora(), quien, c) {
            Ok(Ok(r)) => r,
            Ok(Err(r)) => {
                return Err(Error(
                    StatusCode::TOO_MANY_REQUESTS,
                    match r {
                        Rechazo::Direccion => "Esa dirección ya recibió hace poco.",
                        Rechazo::Ip => "Desde su conexión ya se pidió hace poco.",
                        Rechazo::TopeDiario => "El faucet ya repartió el tope del día.",
                    },
                ));
            }
            Err(e) => {
                eprintln!("no se pudo anotar el envío, no se envía: {e:#}");
                return Err(NO_AHORA);
            }
        };
        let armado = tokio::time::timeout(PLAZO, self.armar(cartera, destino))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("el nodo no contesta")));
        let envio = match armado {
            Ok(e) => e,
            Err(e) => {
                eprintln!("no se pudo armar el envío: {e:#}");
                if let Err(e) = limites.liberar(reserva) {
                    eprintln!("no se pudo deshacer la anotación: {e:#}");
                }
                return Err(NO_AHORA);
            }
        };
        // Desde aquí la tx pudo salir aunque falle la respuesta: la reserva queda.
        match tokio::time::timeout(PLAZO, cartera::enviar(&self.rpc, &envio)).await {
            Ok(Ok(txid)) => {
                eprintln!("enviado: {} QTIC, tx {txid}", format_qtic(envio.monto));
                Ok(txid)
            }
            Ok(Err(e)) => {
                eprintln!("el nodo no confirmó el envío: {e:#}");
                Err(NO_AHORA)
            }
            Err(_) => {
                eprintln!("el nodo no contestó al difundir");
                Err(NO_AHORA)
            }
        }
    }

    async fn armar(&self, w: &mut Cartera, destino: &str) -> anyhow::Result<cartera::Envio> {
        self.cfg.servidor.comprobar_nodo(&self.rpc).await?;
        let e = w
            .preparar_envio(&self.rpc, destino, self.cfg.monto, None)
            .await?;
        ensure!(
            e.tasa <= TASA_MAXIMA_POR_DEFECTO,
            "tarifa de {} quanta/vB: demasiado alta",
            e.tasa
        );
        let saldo = cartera::saldo(&w.monedas(&self.rpc).await?).confirmado;
        let queda = saldo.saturating_sub(e.monto.saturating_add(e.tarifa));
        ensure!(
            queda >= self.cfg.reserva_minima,
            "quedarían {} QTIC confirmados, menos que la reserva de {}",
            format_qtic(queda),
            format_qtic(self.cfg.reserva_minima)
        );
        Ok(e)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pedido {
    direccion: String,
    reto: Option<String>,
    nonce: Option<u64>,
}

type S = State<Arc<Faucet>>;
type Par = ConnectInfo<SocketAddr>;

async fn pedir_envio(
    State(f): S,
    ConnectInfo(par): Par,
    h: HeaderMap,
    Json(p): Json<Pedido>,
) -> Result<Json<Value>, Error> {
    let quien = f.visitante(par, &h)?;
    let Ok(c) = cartera::decodificar_destino(&f.cfg.servidor.params, &p.direccion) else {
        return Err(Error(
            StatusCode::BAD_REQUEST,
            match f.cfg.servidor.params.network {
                Network::Testnet => "Dirección inválida: solo direcciones de testnet (tqt1…).",
                _ => "Dirección inválida: solo direcciones de regtest (rqt1…).",
            },
        ));
    };
    if f.cfg.captcha {
        let ok = match (&p.reto, p.nonce) {
            (Some(r), Some(n)) => abrir(&f.retos).comprobar(ahora(), &quien, &p.direccion, r, n),
            _ => false,
        };
        if !ok {
            return Err(Error(
                StatusCode::FORBIDDEN,
                "Falta la comprobación del navegador, o venció. Vuelva a intentarlo.",
            ));
        }
    }
    // En su propia tarea: si el visitante corta, el envío termina y queda bien anotado.
    let tarea = tokio::spawn(async move {
        let Ok(_turno) = f.cola.try_acquire() else {
            return Err(Error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Hay muchos pedidos en curso. Pruebe en un momento.",
            ));
        };
        f.enviar(&quien, &p.direccion, &c).await
    });
    let txid = tarea.await.unwrap_or(Err(NO_AHORA))?;
    Ok(Json(json!({ "txid": txid })))
}

async fn pedir_reto(
    State(f): S,
    ConnectInfo(par): Par,
    h: HeaderMap,
) -> Result<Json<Value>, Error> {
    let quien = f.visitante(par, &h)?;
    let reto = abrir(&f.retos)
        .emitir(ahora(), &quien)
        .map_err(|_| NO_AHORA)?;
    Ok(Json(json!({ "reto": reto, "bits": f.cfg.captcha_bits })))
}

async fn estado(State(f): S) -> Json<Value> {
    Json(json!({
        "red": f.cfg.servidor.params.network.name(),
        "prefijo": format!("{}1", f.cfg.servidor.params.hrp),
        "monto": format_qtic(f.cfg.monto),
        "horas": f.cfg.espera / 3_600,
        "captcha": f.cfg.captcha,
    }))
}

fn archivo(tipo: &'static str, cuerpo: &'static str) -> axum::routing::MethodRouter<Arc<Faucet>> {
    get(move || async move { ([(header::CONTENT_TYPE, tipo)], cuerpo) })
}

/// Abre la cartera y los topes, comprueba el nodo y atiende hasta que se corte el proceso.
pub async fn servir(cfg: Config) -> anyhow::Result<()> {
    let rpc = cfg.servidor.rpc()?;
    let cartera = Cartera::new(cfg.servidor.params.clone(), &cfg.frase()?, "", 0)?;
    cfg.servidor.comprobar_nodo(&rpc).await?;
    let limites = Limites::abrir(
        &cfg.estado,
        cfg.servidor.params.network.name(),
        Topes {
            monto: cfg.monto,
            tope_diario: cfg.tope_diario,
            espera: cfg.espera,
        },
    )?;
    if cfg.servidor.params.network == Network::Testnet {
        eprintln!("{}", quantic_wallet::AVISO_TESTNET);
    }
    let propia = cartera
        .direcciones()
        .first()
        .ok_or_else(|| anyhow::anyhow!("cartera sin direcciones"))?;
    eprintln!("Recargue el faucet en: {}", cartera.texto(propia)?);

    let escucha = tokio::net::TcpListener::bind(cfg.servidor.escuchar).await?;
    eprintln!(
        "Faucet de {} en http://{}",
        cfg.servidor.params.network.name(),
        escucha.local_addr()?
    );
    let f = Arc::new(Faucet {
        rpc,
        retos: MutexStd::new(Retos::new(cfg.captcha_bits)?),
        visitantes: Visitantes::new(&cfg.servidor),
        cola: Semaphore::new(COLA),
        seudonimo: limites.seudonimos(),
        caja: Mutex::new(Caja { cartera, limites }),
        cfg,
    });
    let g = f.clone();
    tokio::spawn(async move {
        let mut cada = tokio::time::interval(Duration::from_secs(600));
        loop {
            cada.tick().await;
            if let Err(e) = g.caja.lock().await.limites.limpiar(ahora()) {
                eprintln!("no se pudo borrar lo vencido: {e:#}");
            }
        }
    });
    let js = "text/javascript; charset=utf-8";
    let app = Router::new()
        .route(
            "/",
            archivo(
                "text/html; charset=utf-8",
                include_str!("../web/index.html"),
            ),
        )
        .route("/faucet.js", archivo(js, include_str!("../web/faucet.js")))
        .route("/pow.js", archivo(js, include_str!("../web/pow.js")))
        .route(
            "/estilo.css",
            archivo("text/css; charset=utf-8", include_str!("../web/estilo.css")),
        )
        .route("/estado", get(estado))
        .route("/reto", get(pedir_reto))
        .route("/enviar", post(pedir_envio))
        .layer(DefaultBodyLimit::max(2_048))
        .with_state(f)
        .layer(axum::middleware::map_response(|r| async {
            cabeceras(r, CSP)
        }));
    axum::serve(
        escucha,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
