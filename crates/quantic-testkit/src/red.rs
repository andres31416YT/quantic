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
    process::{Child, Command},
    sync::{
        Arc,
        atomic::{AtomicU16, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use quantic_cli::rpc::Rpc;
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::watch};

/// Nodos de la red.
pub const NODOS: usize = 4;

/// Intentos de arrancar un nodo con otro puerto cuando el elegido resultó ocupado.
pub const INTENTOS_PUERTO: usize = 20;

/// Un nodo no pudo escuchar porque su puerto ya estaba en uso (`AddrInUse`). Lleva lo que el
/// proceso escribió, para el mensaje de error si se acaban los intentos.
#[derive(Debug)]
pub struct PuertoOcupado(pub String);

/// Si lo que escribió un nodo dice que no pudo escuchar porque el puerto estaba en uso.
///
/// `quanticd` termina con ese error, sea el puerto P2P o el del RPC (#119). `bitcoind` lo
/// anota en su `debug.log`. Por eso se mira la salida y no solo si el proceso terminó. Solo cuenta
/// este error: cualquier otro sigue haciendo fallar la prueba. También sirve para otros
/// procesos del arnés, como el exportador de métricas (Python escribe
/// `OSError: [Errno 98] Address already in use`).
pub fn dice_puerto_ocupado(log: &str) -> bool {
    log.contains("Address already in use")
        || log.contains("os error 98")
        || log.contains("os error 48")
        || log.contains("os error 10048")
}

/// Escucha en un puerto que elige el sistema. No queda ningún hueco entre elegirlo y usarlo:
/// para los sockets del propio arnés. El puerto sale con `local_addr()`.
pub async fn escuchar_libre() -> tokio::net::TcpListener {
    tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap()
}

/// Puerto libre para un proceso hijo, elegido como en `cartera_regtest.rs`: por debajo del rango
/// efímero de Linux y con un contador por proceso. Entre elegirlo y que el hijo lo abra hay un
/// hueco que no se puede cerrar desde aquí; por eso [`Nodo::arrancar`] y [`Red`] vuelven a
/// intentar con otro puerto si el hijo dice [`PuertoOcupado`].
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

/// Llama a `intento` hasta que arranque, con otro puerto cada vez, solo si el anterior dijo
/// [`PuertoOcupado`]. Si se acaban los [`INTENTOS_PUERTO`], la prueba falla con el último log.
async fn reintentar(mut intento: impl AsyncFnMut() -> Result<Nodo, PuertoOcupado>) -> Nodo {
    let mut ultimo = String::new();
    for _ in 0..INTENTOS_PUERTO {
        match intento().await {
            Ok(n) => return n,
            Err(PuertoOcupado(log)) => ultimo = log,
        }
    }
    panic!("puerto ocupado en los {INTENTOS_PUERTO} intentos:\n{ultimo}");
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
    /// Un nodo suelto que solo se conecta a `127.0.0.1:connect`. Si un puerto resulta ocupado,
    /// vuelve a intentar con otro puerto RPC, hasta [`INTENTOS_PUERTO`] veces; el P2P lo elige
    /// quien llama. Cualquier otro error hace fallar la prueba.
    pub async fn arrancar(
        bin: &Path,
        dir: &Path,
        p2p_port: u16,
        connect: u16,
        extra: &str,
    ) -> Self {
        reintentar(async || Self::intentar(bin, dir, p2p_port, connect, extra).await).await
    }

    /// Como [`Nodo::arrancar`], pero el puerto P2P también lo elige el arnés: si resulta ocupado,
    /// vuelve a intentar con otro P2P y otro RPC.
    pub async fn arrancar_libre(bin: &Path, dir: &Path, connect: u16, extra: &str) -> Self {
        reintentar(async || Self::intentar(bin, dir, puerto_libre(), connect, extra).await).await
    }

    /// Un intento de [`Nodo::arrancar`]: `Err` solo si un puerto estaba ocupado.
    pub async fn intentar(
        bin: &Path,
        dir: &Path,
        p2p_port: u16,
        connect: u16,
        extra: &str,
    ) -> Result<Self, PuertoOcupado> {
        Self::intentar_en(bin, dir, p2p_port, puerto_libre(), connect, extra).await
    }

    /// Como [`Nodo::intentar`], con el puerto RPC dado: para volver a arrancar un nodo con los
    /// mismos puertos ([`Red::reiniciar`]).
    pub async fn intentar_en(
        bin: &Path,
        dir: &Path,
        p2p_port: u16,
        rpc_port: u16,
        connect: u16,
        extra: &str,
    ) -> Result<Self, PuertoOcupado> {
        std::fs::create_dir_all(dir).unwrap();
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
        let salida = dir.join("salida.log");
        Self::lanzar(orden, &cookie, &[&salida], p2p_port, rpc_port, Rpc::new).await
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
        reintentar(async || Self::intentar_bitcoind(bin, dir, p2p_port, connect, extra).await).await
    }

    /// Un intento de [`Nodo::arrancar_bitcoind`]: `Err` solo si un puerto estaba ocupado.
    pub async fn intentar_bitcoind(
        bin: &Path,
        dir: &Path,
        p2p_port: u16,
        connect: u16,
        extra: &[&str],
    ) -> Result<Self, PuertoOcupado> {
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
        let salida = dir.join("salida.log");
        let debug = dir.join("regtest").join("debug.log");
        // El debug.log de un intento anterior diría «ocupado» otra vez.
        let _ = std::fs::remove_file(&debug);
        Self::lanzar(
            orden,
            &cookie,
            &[&salida, &debug],
            p2p_port,
            rpc_port,
            cliente,
        )
        .await
    }

    /// Lanza el proceso y espera a que el RPC responda con la credencial de su cookie. Su
    /// salida va a `logs[0]`; si en algún log aparece [`PuertoOcupado`], mata el proceso y lo
    /// devuelve. Cualquier otra forma de no arrancar hace fallar la prueba, con lo que escribió.
    async fn lanzar(
        mut orden: Command,
        cookie: &Path,
        logs: &[&Path],
        p2p_port: u16,
        rpc_port: u16,
        cliente: impl Fn(String, String) -> Rpc,
    ) -> Result<Self, PuertoOcupado> {
        // Una cookie de un intento anterior no vale para este proceso.
        let _ = std::fs::remove_file(cookie);
        let salida = std::fs::File::create(logs[0]).unwrap();
        let mut child = orden
            .stdout(salida.try_clone().unwrap())
            .stderr(salida)
            .spawn()
            .unwrap();
        let leer = || -> String {
            logs.iter()
                .map(|l| std::fs::read_to_string(l).unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let inicio = Instant::now();
        let rpc = loop {
            let t = std::fs::read_to_string(cookie).unwrap_or_default();
            if !t.trim().is_empty() {
                let r = cliente(format!("http://127.0.0.1:{rpc_port}"), t.trim().into());
                if r.call("getblockchaininfo", vec![]).await.is_ok() {
                    break r;
                }
            }
            let terminado = child.try_wait().unwrap();
            let log = leer();
            if dice_puerto_ocupado(&log) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(PuertoOcupado(log));
            }
            if let Some(s) = terminado {
                panic!("el nodo terminó al arrancar: {s}\n{log}");
            }
            assert!(
                inicio.elapsed() < Duration::from_secs(60),
                "el nodo no arrancó"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        Ok(Self {
            child,
            rpc,
            rpc_port,
            p2p_port,
        })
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
    /// Carpeta y puerto de entrada (el puente que lleva al siguiente) de cada nodo, para
    /// [`Red::reiniciar`].
    carpetas: Vec<(PathBuf, u16)>,
    _dir: Carpeta,
}

struct Carpeta(PathBuf);

impl Drop for Carpeta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Puente `escucha → 127.0.0.1:destino`. Mientras `abierto` sea falso corta lo que había y no
/// acepta: los intentos quedan en la cola del sistema y siguen en cuanto se abre. El puerto de
/// destino se lee en cada conexión (0: el nodo todavía no arrancó, y la conexión se corta).
async fn puente(
    escucha: tokio::net::TcpListener,
    destino: Arc<AtomicU16>,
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
        let destino = SocketAddr::from(([127, 0, 0, 1], destino.load(Ordering::SeqCst)));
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
            Nodo::intentar(bin, dir, p2p, connect, extra).await
        })
        .await
    }

    /// La misma red, con los nodos que arranque `nodo(carpeta, puerto P2P, puerto al que se
    /// conecta)`. Si `nodo` dice [`PuertoOcupado`], se vuelve a llamar con otro puerto P2P.
    pub async fn arrancar_con(
        nombre: &str,
        nodo: impl AsyncFn(&Path, u16, u16) -> Result<Nodo, PuertoOcupado>,
    ) -> Self {
        let dir = Carpeta(
            std::env::temp_dir().join(format!("quantic-red-{nombre}-{}", std::process::id())),
        );
        let _ = std::fs::remove_dir_all(&dir.0);
        // El puerto P2P de cada nodo; el puente que lleva a él lo lee en cada conexión, porque
        // cambia si el nodo tiene que volver a arrancar con otro.
        let p2p: Vec<Arc<AtomicU16>> = (0..NODOS).map(|_| Arc::new(AtomicU16::new(0))).collect();
        let (unida, cruza) = watch::channel(true);
        // Los enlaces dentro de un grupo no se cortan nunca.
        let (siempre, dentro) = watch::channel(true);
        let mut nodos = Vec::new();
        let mut carpetas = Vec::new();
        for i in 0..NODOS {
            let sig = (i + 1) % NODOS;
            let escucha = escuchar_libre().await;
            let entrada = escucha.local_addr().unwrap().port();
            // 1 → 2 y 3 → 0 cruzan de un grupo al otro.
            let estado = if i % 2 == 1 { &cruza } else { &dentro };
            tokio::spawn(puente(escucha, p2p[sig].clone(), estado.clone()));
            let d = dir.0.join(format!("n{i}"));
            carpetas.push((d.clone(), entrada));
            let mut ultimo = String::new();
            let mut arrancado = None;
            for _ in 0..INTENTOS_PUERTO {
                let puerto = puerto_libre();
                p2p[i].store(puerto, Ordering::SeqCst);
                match nodo(&d, puerto, entrada).await {
                    Ok(n) => {
                        arrancado = Some(n);
                        break;
                    }
                    Err(PuertoOcupado(log)) => ultimo = log,
                }
            }
            let Some(n) = arrancado else {
                panic!("n{i}: puerto ocupado en los {INTENTOS_PUERTO} intentos:\n{ultimo}");
            };
            nodos.push(n);
        }
        // Los puentes de adentro viven lo que la red.
        tokio::spawn(async move { siempre.closed().await });
        let red = Self {
            nodos,
            unida,
            carpetas,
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

    /// Mata el nodo `i` y lo vuelve a arrancar con `bin`, `extra`, la misma carpeta y los mismos
    /// puertos (P2P y RPC), así que quien lo usaba sigue en la misma dirección. Vuelve cuando el
    /// anillo está otra vez conectado y el nodo reiniciado tiene la misma punta que los demás
    /// (hasta 60 s, como [`esperar`]). Su mempool empieza vacía.
    ///
    /// Sin `production` la cadena vive en memoria, así que el nodo vuelve desde el génesis y la
    /// baja otra vez de sus pares. Si la prueba lo usara antes de que termine (por ejemplo, para
    /// minar), vería una cadena a medias o crearía un bloque rival a la misma altura que la red,
    /// con el mismo trabajo: un empate que nadie resuelve hasta el bloque siguiente.
    pub async fn reiniciar(&mut self, i: usize, bin: &str, extra: &str) {
        let (p2p, rpc) = (self.nodos[i].p2p_port, self.nodos[i].rpc_port);
        let (dir, entrada) = self.carpetas[i].clone();
        // El viejo suelta los puertos antes de que arranque el nuevo.
        let _ = self.nodos[i].child.kill();
        let _ = self.nodos[i].child.wait();
        let mut ultimo = String::new();
        for _ in 0..INTENTOS_PUERTO {
            match Nodo::intentar_en(Path::new(bin), &dir, p2p, rpc, entrada, extra).await {
                Ok(n) => {
                    self.nodos[i] = n;
                    self.esperar_pares(2).await;
                    self.esperar_misma_punta(i).await;
                    return;
                }
                Err(PuertoOcupado(log)) => {
                    ultimo = log;
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
            }
        }
        panic!("n{i}: no volvió a arrancar con los mismos puertos:\n{ultimo}");
    }

    /// Espera a que el nodo `i` y todos los demás tengan la misma punta.
    async fn esperar_misma_punta(&self, i: usize) {
        esperar(
            &format!("n{i} reiniciado con la misma punta que los demás"),
            async || {
                let mut puntas = Vec::with_capacity(self.nodos.len());
                for n in &self.nodos {
                    puntas.push(n.punta().await);
                }
                puntas.windows(2).all(|w| w[0] == w[1])
            },
        )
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
