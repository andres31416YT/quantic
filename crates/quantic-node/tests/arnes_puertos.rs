//! El arnés de red (`quantic_testkit::red`) ante puertos ocupados: vuelve a intentar con otro
//! puerto solo si el nodo dice `AddrInUse`, y cualquier otro error sigue haciendo fallar la
//! prueba. Regtest en 127.0.0.1, en una carpeta temporal; los nodos se matan al terminar.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use quantic_testkit::red::{Nodo, PuertoOcupado, Red, puerto_libre};

const BIN: &str = env!("CARGO_BIN_EXE_quanticd");

/// Carpeta temporal que se borra al soltarla.
struct Carpeta(PathBuf);

impl Carpeta {
    fn nueva(nombre: &str) -> Self {
        let d = std::env::temp_dir().join(format!("quantic-arnes-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Self(d)
    }
}

impl Drop for Carpeta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Un puerto P2P ocupado: el intento devuelve `PuertoOcupado`, con el error en el log.
#[tokio::test]
async fn puerto_p2p_ocupado_da_puerto_ocupado() {
    let dir = Carpeta::nueva("p2p");
    let ocupado = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let p2p = ocupado.local_addr().unwrap().port();
    match Nodo::intentar(Path::new(BIN), &dir.0, p2p, puerto_libre(), "").await {
        Err(PuertoOcupado(log)) => assert!(!log.is_empty()),
        Ok(_) => panic!("arrancó con el puerto P2P ocupado"),
    }
}

/// Lo que el arnés supone de `quanticd`: con el puerto RPC ocupado no termina, pero lo anota en
/// su salida. Por eso el arnés mira la salida y no solo si el proceso terminó.
#[tokio::test]
async fn puerto_rpc_ocupado_se_anota_sin_terminar() {
    let dir = Carpeta::nueva("rpc");
    std::fs::create_dir_all(&dir.0).unwrap();
    let ocupado = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let rpc = ocupado.local_addr().unwrap().port();
    let cfg = dir.0.join("q.toml");
    std::fs::write(
        &cfg,
        format!(
            "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{}'\n\
             rpc_listen = '127.0.0.1:{rpc}'\nconnect = ['127.0.0.1:{}']\n\
             dnsseed = false\nfixedseeds = false\n",
            dir.0.join("datos").display(),
            puerto_libre(),
            puerto_libre()
        ),
    )
    .unwrap();
    let log = dir.0.join("salida.log");
    let salida = std::fs::File::create(&log).unwrap();
    let mut hijo = Command::new(BIN)
        .arg("--config")
        .arg(&cfg)
        .stdout(salida.try_clone().unwrap())
        .stderr(salida)
        .spawn()
        .unwrap();
    let inicio = Instant::now();
    let texto = loop {
        let t = std::fs::read_to_string(&log).unwrap_or_default();
        if t.contains("Address already in use")
            || t.contains("os error 48")
            || t.contains("os error 10048")
        {
            break t;
        }
        if inicio.elapsed() > Duration::from_secs(30) {
            let _ = hijo.kill();
            panic!("no anotó el puerto RPC ocupado:\n{t}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let sigue = hijo.try_wait().unwrap().is_none();
    let _ = hijo.kill();
    let _ = hijo.wait();
    assert!(texto.contains("RPC"), "{texto}");
    assert!(sigue, "terminó: el arnés ya lo vería sin leer la salida");
}

/// Cualquier otro error al arrancar no se reintenta: la prueba falla con lo que escribió el nodo.
#[tokio::test]
#[should_panic(expected = "el nodo terminó al arrancar")]
async fn otro_error_no_se_reintenta() {
    let dir = Carpeta::nueva("otro");
    // Una clave repetida hace que la configuración no se pueda leer.
    Nodo::arrancar(
        Path::new(BIN),
        &dir.0,
        puerto_libre(),
        puerto_libre(),
        "network = 'regtest'",
    )
    .await;
}

/// La red se arma aunque el puerto P2P de un nodo esté ocupado en su primer intento: ese nodo
/// vuelve a arrancar con otro puerto y el puente que lleva a él lo sigue.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "la red de 4 nodos solo se usa en Linux (trabajo pruebas-red)"
)]
async fn la_red_se_arma_aunque_un_puerto_este_ocupado() {
    let llamadas = AtomicUsize::new(0);
    let ocupados = Mutex::new(Vec::new());
    let red = Red::arrancar_con("arnes-ocupado", async |d: &Path, p2p, connect| {
        // La segunda llamada es el primer intento de n1: se le ocupa el puerto de verdad.
        if llamadas.fetch_add(1, Ordering::SeqCst) == 1 {
            ocupados
                .lock()
                .unwrap()
                .push(TcpListener::bind(("127.0.0.1", p2p)).unwrap());
        }
        Nodo::intentar(Path::new(BIN), d, p2p, connect, "").await
    })
    .await;
    // 4 nodos y un reintento. `arrancar_con` ya esperó el anillo completo (2 pares por nodo).
    assert_eq!(llamadas.load(Ordering::SeqCst), 5);
    let ocupado = ocupados.lock().unwrap()[0].local_addr().unwrap().port();
    assert_ne!(red.nodos[1].p2p_port, ocupado);
}
