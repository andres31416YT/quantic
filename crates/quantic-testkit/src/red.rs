//! Red regtest de 4 `quanticd` reales en 127.0.0.1, que se puede partir en dos y volver a unir.
//!
//! Misma topología que `scripts/regtest-4-nodos.sh`: el anillo `n0 → n1 → n2 → n3 → n0`, que se
//! parte en {n0, n1} y {n2, n3}. Allí cada nodo tiene su IP y se corta con `setban`; aquí todos
//! comparten la IP, así que cada enlace pasa por un puente TCP del arnés y partir la red es
//! cerrar los dos puentes que cruzan. Los nodos usan `connect`: no buscan otros pares.
//!
//! Solo regtest, en una carpeta temporal; los procesos se matan al soltar [`Red`].
use std::{
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use quantic_cli::rpc::Rpc;
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::watch};

/// Nodos de la red.
pub const NODOS: usize = 4;

/// Puerto libre, elegido como en `cartera_regtest.rs`: por debajo del rango efímero de Linux y
/// con un contador por proceso, para que el sistema no se lo dé a otra conexión antes de usarlo.
pub fn puerto_libre() -> u16 {
    static SIGUIENTE: AtomicU32 = AtomicU32::new(0);
    let base = 20_000 + (std::process::id() % 200) * 40;
    loop {
        let n = SIGUIENTE.fetch_add(1, Ordering::SeqCst);
        let p = u16::try_from(base + n % 4_000).unwrap();
        // Ni los puertos de otra red (que el nodo rechaza).
        if [9733, 9734, 19733, 19734, 29733, 29734].contains(&p) {
            continue;
        }
        if TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
}

/// Espera hasta 60 s a que `ok` sea cierto.
pub async fn esperar(que: &str, mut ok: impl AsyncFnMut() -> bool) {
    let inicio = Instant::now();
    while !ok().await {
        assert!(
            inicio.elapsed() < Duration::from_secs(60),
            "tiempo agotado: {que}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Un `quanticd`, que se mata al soltarlo.
pub struct Nodo {
    child: Child,
    pub rpc: Rpc,
    pub rpc_port: u16,
    pub p2p_port: u16,
}

impl Drop for Nodo {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Nodo {
    /// Un nodo suelto que solo se conecta a `127.0.0.1:connect`.
    pub async fn arrancar(
        bin: &Path,
        dir: &Path,
        p2p_port: u16,
        connect: u16,
        extra: &str,
    ) -> Self {
        std::fs::create_dir_all(dir).unwrap();
        let rpc_port = puerto_libre();
        let cfg = dir.join("q.toml");
        std::fs::write(
            &cfg,
            format!(
                "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{p2p_port}'\n\
                 rpc_listen = '127.0.0.1:{rpc_port}'\nconnect = ['127.0.0.1:{connect}']\n\
                 dnsseed = false\nfixedseeds = false\n{extra}\n",
                dir.join("datos").display()
            ),
        )
        .unwrap();
        let mut orden = Command::new(bin);
        orden.arg("--config").arg(&cfg);
        let cookie = dir.join("datos").join("regtest").join(".cookie");
        Self::lanzar(orden, &cookie, p2p_port, rpc_port, Rpc::new).await
    }

    /// Lo mismo con un `bitcoind` regtest, para comparar la misma carga en las dos cadenas.
    /// `extra`: opciones de su línea de órdenes.
    pub async fn arrancar_bitcoind(
        bin: &Path,
        dir: &Path,
        p2p_port: u16,
        connect: u16,
        extra: &[&str],
    ) -> Self {
        std::fs::create_dir_all(dir).unwrap();
        let rpc_port = puerto_libre();
        let mut orden = Command::new(bin);
        orden
            .arg("-regtest")
            .arg(format!("-datadir={}", dir.display()))
            .args(["-listen=1", "-dnsseed=0", "-fixedseeds=0", "-discover=0"])
            .args(["-listenonion=0", "-natpmp=0", "-printtoconsole=0"])
            .arg(format!("-bind=127.0.0.1:{p2p_port}"))
            .arg(format!("-connect=127.0.0.1:{connect}"))
            .args(["-rpcbind=127.0.0.1", "-rpcallowip=127.0.0.1"])
            .arg(format!("-rpcport={rpc_port}"))
            .args(extra);
        let cookie = dir.join("regtest").join(".cookie");
        let cliente = |url: String, t: String| {
            let (u, c) = t.split_once(':').unwrap();
            Rpc::con_usuario(url, u.into(), c.to_string().into()).unwrap()
        };
        Self::lanzar(orden, &cookie, p2p_port, rpc_port, cliente).await
    }

    /// Lanza el proceso y espera a que el RPC responda con la credencial de su cookie.
    async fn lanzar(
        mut orden: Command,
        cookie: &Path,
        p2p_port: u16,
        rpc_port: u16,
        cliente: impl Fn(String, String) -> Rpc,
    ) -> Self {
        let mut child = orden
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let inicio = Instant::now();
        let rpc = loop {
            let t = std::fs::read_to_string(cookie).unwrap_or_default();
            if !t.trim().is_empty() {
                let r = cliente(format!("http://127.0.0.1:{rpc_port}"), t.trim().into());
                if r.call("getblockchaininfo", vec![]).await.is_ok() {
                    break r;
                }
            }
            if let Some(s) = child.try_wait().unwrap() {
                panic!("el nodo terminó al arrancar: {s}");
            }
            assert!(
                inicio.elapsed() < Duration::from_secs(60),
                "el nodo no arrancó"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        Self {
            child,
            rpc,
            rpc_port,
            p2p_port,
        }
    }

    /// Identificador del proceso (para medir su CPU y su memoria).
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Llama al RPC; un error hace fallar la prueba.
    pub async fn rpc(&self, metodo: &str, params: Vec<Value>) -> Value {
        self.rpc.call(metodo, params).await.unwrap()
    }

    pub async fn minar(&self, n: u64, a: &str) {
        let ids = self
            .rpc("generatetoaddress", vec![json!(n), json!(a)])
            .await;
        assert_eq!(ids.as_array().unwrap().len() as u64, n);
    }

    pub async fn punta(&self) -> String {
        let v = self.rpc("getbestblockhash", vec![]).await;
        v.as_str().unwrap().to_string()
    }
}

/// La red. Se suelta entera: primero los nodos, después su carpeta.
pub struct Red {
    pub nodos: Vec<Nodo>,
    unida: watch::Sender<bool>,
    _dir: Carpeta,
}

struct Carpeta(PathBuf);

impl Drop for Carpeta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Puente `escucha → destino`. Mientras `abierto` sea falso corta lo que había y no acepta:
/// los intentos quedan en la cola del sistema y siguen en cuanto se abre.
async fn puente(
    escucha: tokio::net::TcpListener,
    destino: SocketAddr,
    mut abierto: watch::Receiver<bool>,
) {
    loop {
        if abierto.wait_for(|a| *a).await.is_err() {
            return;
        }
        let mut entra = tokio::select! {
            r = escucha.accept() => match r {
                Ok((s, _)) => s,
                Err(_) => continue,
            },
            _ = abierto.wait_for(|a| !*a) => continue,
        };
        let mut cierre = abierto.clone();
        tokio::spawn(async move {
            let Ok(mut sale) = TcpStream::connect(destino).await else {
                return;
            };
            tokio::select! {
                _ = tokio::io::copy_bidirectional(&mut entra, &mut sale) => {}
                _ = cierre.wait_for(|a| !*a) => {}
            }
        });
    }
}

impl Red {
    /// Arranca los 4 nodos con `quanticd` en `bin` y espera a que el anillo esté conectado.
    /// `extra`: líneas que se agregan a la configuración de todos.
    pub async fn arrancar(bin: &str, nombre: &str, extra: &str) -> Self {
        let bin = Path::new(bin);
        Self::arrancar_con(nombre, async |dir: &Path, p2p, connect| {
            Nodo::arrancar(bin, dir, p2p, connect, extra).await
        })
        .await
    }

    /// La misma red, con los nodos que arranque `nodo(carpeta, puerto P2P, puerto al que se
    /// conecta)`.
    pub async fn arrancar_con(nombre: &str, nodo: impl AsyncFn(&Path, u16, u16) -> Nodo) -> Self {
        let dir = Carpeta(
            std::env::temp_dir().join(format!("quantic-red-{nombre}-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        let p2p: Vec<u16> = (0..NODOS).map(|_| puerto_libre()).collect();
        let (unida, cruza) = watch::channel(true);
        // Los enlaces dentro de un grupo no se cortan nunca.
        let (siempre, dentro) = watch::channel(true);
        let mut nodos = Vec::new();
        for i in 0..NODOS {
            let sig = (i + 1) % NODOS;
            let entrada = puerto_libre();
            let escucha = tokio::net::TcpListener::bind(("127.0.0.1", entrada))
                .await
                .unwrap();
            // 1 → 2 y 3 → 0 cruzan de un grupo al otro.
            let estado = if i % 2 == 1 { &cruza } else { &dentro };
            tokio::spawn(puente(
                escucha,
                SocketAddr::from(([127, 0, 0, 1], p2p[sig])),
                estado.clone(),
            ));
            let d = dir.0.join(format!("n{i}"));
            nodos.push(nodo(&d, p2p[i], entrada).await);
        }
        // Los puentes de adentro viven lo que la red.
        tokio::spawn(async move { siempre.closed().await });
        let red = Self {
            nodos,
            unida,
            _dir: dir,
        };
        red.esperar_pares(2).await;
        red
    }

    async fn esperar_pares(&self, n: u64) {
        esperar(&format!("{n} conexiones por nodo"), async || {
            for x in &self.nodos {
                if x.rpc("getconnectioncount", vec![]).await != json!(n) {
                    return false;
                }
            }
            true
        })
        .await;
    }

    /// Parte la red en {n0, n1} y {n2, n3}; vuelve cuando no queda ningún enlace entre ellos.
    pub async fn partir(&self) {
        self.unida.send_replace(false);
        self.esperar_pares(1).await;
    }

    /// Vuelve a unir los dos grupos; vuelve cuando el anillo está completo.
    pub async fn unir(&self) {
        self.unida.send_replace(true);
        self.esperar_pares(2).await;
    }

    /// Espera a que los nodos `cuales` tengan la punta `id`.
    pub async fn esperar_punta(&self, cuales: &[usize], id: &str) {
        esperar(&format!("{cuales:?} en la punta {id}"), async || {
            for i in cuales {
                if self.nodos[*i].punta().await != id {
                    return false;
                }
            }
            true
        })
        .await;
    }

    /// Mina `n` bloques en el nodo `en` y espera a que lleguen a `cuales`. Devuelve la punta.
    pub async fn minar(&self, en: usize, n: u64, a: &str, cuales: &[usize]) -> String {
        self.nodos[en].minar(n, a).await;
        let id = self.nodos[en].punta().await;
        self.esperar_punta(cuales, &id).await;
        id
    }
}
