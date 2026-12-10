//! Apoyo compartido de las pruebas con nodos reales (sincronización, retransmisión,
//! checkpoints): topología fija y registro de los nodos en memoria.
//!
//! **Topología fija.** En regtest la libreta de direcciones acepta 127.0.0.1, así que un nodo
//! sin `connect` aprendía por gossip las direcciones de los demás y abría salientes y
//! conexiones de prueba propias: la topología real no era la que la prueba describía. Con
//! [`SIN_DIRECCION`] en `addr_from` y `advertise: None`, ningún nodo anuncia su dirección, la
//! libreta queda vacía y los únicos enlaces son los de `connect`/`addnode`.
//! [`esperar_enlaces`] comprueba que estén todos listos, y que no haya otros, antes de minar.
//!
//! **Registro en memoria.** [`registro`] instala (una vez por proceso) un suscriptor de
//! `tracing` que guarda las últimas líneas en memoria. El guardián que devuelve las imprime
//! solo si la prueba falla. Las pruebas de un mismo binario corren en paralelo, así que el
//! volcado puede traer líneas de otras: la tabla de nodos dice qué dirección es cuál.
#![allow(dead_code)]

use std::{
    collections::VecDeque,
    io,
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use quantic_p2p::connman::ConnMan;
use tracing_subscriber::EnvFilter;

/// `addr_from` de los nodos de prueba: puerto 0 = "no anuncio dirección de escucha".
pub const SIN_DIRECCION: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
    std::net::Ipv4Addr::LOCALHOST,
    0,
));

/// Enlaces con el apretón de manos terminado.
pub fn listos(cm: &ConnMan) -> usize {
    cm.peer_info().iter().filter(|p| p.ready).count()
}

/// Espera a que cada nodo tenga exactamente `n` enlaces listos (ni uno menos ni uno más).
pub async fn esperar_enlaces(nodos: &[(&str, &ConnMan, usize)]) {
    let inicio = Instant::now();
    while inicio.elapsed() < Duration::from_secs(30) {
        if nodos.iter().all(|(_, cm, n)| listos(cm) == *n) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let estado: Vec<String> = nodos
        .iter()
        .map(|(nombre, cm, n)| format!("{nombre}: {} de {n}", listos(cm)))
        .collect();
    panic!("los enlaces no quedaron listos: {}", estado.join(", "));
}

const MAX_LINEAS: usize = 50_000;

type Lineas = Arc<Mutex<VecDeque<(Instant, String)>>>;

static LINEAS: OnceLock<Lineas> = OnceLock::new();

/// Escritor de una línea del registro: la guarda al soltarse.
struct Linea {
    buf: Vec<u8>,
    dest: Lineas,
}

impl io::Write for Linea {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Linea {
    fn drop(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let s = String::from_utf8_lossy(&self.buf).trim_end().to_string();
        let mut q = self.dest.lock();
        if q.len() >= MAX_LINEAS {
            q.pop_front();
        }
        q.push_back((Instant::now(), s));
    }
}

/// Guardián del registro de una prueba: si la prueba entra en pánico, imprime lo registrado
/// desde que empezó.
pub struct Registro {
    inicio: Instant,
    nodos: Mutex<Vec<(String, SocketAddr)>>,
}

/// Empieza a registrar. `RUST_LOG` cambia el filtro (por defecto, `debug` del nodo y de p2p).
pub fn registro() -> Registro {
    LINEAS.get_or_init(|| {
        let dest: Lineas = Arc::default();
        let w = dest.clone();
        let filtro = EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("quantic_node=debug,quantic_p2p=debug"));
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filtro)
            .with_ansi(false)
            .with_writer(move || Linea {
                buf: Vec::new(),
                dest: w.clone(),
            })
            .try_init();
        dest
    });
    Registro {
        inicio: Instant::now(),
        nodos: Mutex::new(Vec::new()),
    }
}

impl Registro {
    /// Nombra un nodo para la tabla del volcado.
    pub fn nodo(&self, nombre: &str, addr: SocketAddr) {
        self.nodos.lock().push((nombre.to_string(), addr));
    }
}

impl Drop for Registro {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let Some(lineas) = LINEAS.get() else {
            return;
        };
        let q = lineas.lock();
        let propias: Vec<&(Instant, String)> =
            q.iter().filter(|(t, _)| *t >= self.inicio).collect();
        eprintln!("==== registro de los nodos ({} líneas) ====", propias.len());
        for (nombre, addr) in self.nodos.lock().iter() {
            eprintln!("nodo {nombre} escucha en {addr}");
        }
        for (t, l) in propias {
            eprintln!("+{:>7.3}s {l}", t.duration_since(self.inicio).as_secs_f64());
        }
        eprintln!("==== fin del registro ====");
    }
}
