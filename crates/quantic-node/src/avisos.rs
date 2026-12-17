//! Avisos de bloques para exchanges y servicios: `blocknotify` (un comando por punta nueva) y
//! las esperas largas `waitfornewblock` y `waitforblockheight`.
//!
//! La punta se publica en un canal `watch` cada vez que cambia ([`Avisos::tip_changed`], que se
//! llama después de cada actualización de la cadena). El canal guarda solo la última: un
//! suscriptor lento nunca acumula una cola sin límite, se salta puntas intermedias y siempre ve
//! la más reciente.
//!
//! `blocknotify` ejecuta el programa **sin shell** (argumentos separados, `%s` → id del
//! bloque), con el entorno **vacío** (no hereda nada del nodo: ni variables ni secretos), sin
//! entrada, con un límite de procesos a la vez y un tiempo máximo. Un comando que falla o tarda
//! solo deja un aviso en el registro: nunca detiene el nodo.
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use quantic_chainstate::Chain;
use quantic_primitives::Hash48;
use serde::Deserialize;
use tokio::sync::{Semaphore, watch};
use tracing::{debug, warn};

/// Procesos de `blocknotify` a la vez.
pub const MAX_PROCESOS: usize = 4;
/// Tiempo máximo de un proceso de `blocknotify` (después se mata).
pub const TIEMPO_MAXIMO: Duration = Duration::from_secs(60);
/// Esperas largas (`waitfor*`) a la vez.
pub const MAX_ESPERAS: usize = 32;
/// Espera más larga de `waitfor*`.
pub const ESPERA_MAXIMA: Duration = Duration::from_secs(600);

/// Punta de la cadena activa.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tip {
    /// Altura.
    pub height: u64,
    /// Id del bloque.
    pub hash: Hash48,
}

impl Tip {
    /// La punta de `chain` (altura 0 e id cero sin cadena).
    pub fn of(chain: &Chain) -> Self {
        chain.tip().map_or(
            Self {
                height: 0,
                hash: Hash48::ZERO,
            },
            |t| Self {
                height: t.height,
                hash: t.id,
            },
        )
    }

    /// En JSON: `{"hash", "height"}`.
    pub fn json(self) -> serde_json::Value {
        serde_json::json!({ "hash": self.hash.to_string(), "height": self.height })
    }
}

/// Publicador de la punta y contador de esperas.
pub struct Avisos {
    tip: watch::Sender<Tip>,
    esperas: AtomicUsize,
    /// Cola de `txnotify` (solo si está configurado).
    txs: std::sync::OnceLock<tokio::sync::mpsc::Sender<Hash48>>,
}

impl Avisos {
    /// Con la punta actual de `chain`.
    pub fn new(chain: &Chain) -> Arc<Self> {
        Arc::new(Self {
            tip: watch::Sender::new(Tip::of(chain)),
            esperas: AtomicUsize::new(0),
            txs: std::sync::OnceLock::new(),
        })
    }

    /// Publica la punta de `chain` si cambió. Llamar después de cada cambio de la cadena.
    pub fn tip_changed(&self, chain: &Chain) {
        let t = Tip::of(chain);
        self.tip.send_if_modified(|cur| {
            let changed = *cur != t;
            *cur = t;
            changed
        });
    }

    /// Después de cada cambio de la cadena o de la mempool: publica la punta y, con `txnotify`,
    /// encola las tx de la cartera vigilada recién confirmadas y las que entraron en la mempool.
    pub fn despues(&self, chain: &Chain, mp: &mut quantic_mempool::Mempool) {
        self.tip_changed(chain);
        let confirmadas = chain.state().take_wallet_txs();
        let Some(cola) = self.txs.get() else {
            return;
        };
        let mut ids: Vec<Hash48> = confirmadas.into_iter().map(|t| t.txid).collect();
        for id in mp.take_accepted() {
            if mp
                .get(&id)
                .is_some_and(|e| crate::vigilada::toca_la_cartera(chain, mp, &e.tx))
            {
                ids.push(id);
            }
        }
        for id in ids {
            if cola.try_send(id).is_err() {
                warn!(%id, "txnotify: la cola está llena, se pierde este aviso");
            }
        }
    }

    /// Punta publicada.
    pub fn tip(&self) -> Tip {
        *self.tip.borrow()
    }

    /// Suscripción a las puntas nuevas.
    pub fn subscribe(&self) -> watch::Receiver<Tip> {
        self.tip.subscribe()
    }

    fn reservar(&self) -> Result<EsperaGuard<'_>, String> {
        let n = self.esperas.fetch_add(1, Ordering::SeqCst);
        let g = EsperaGuard(&self.esperas);
        if n >= MAX_ESPERAS {
            return Err(format!(
                "demasiadas esperas a la vez (máximo {MAX_ESPERAS}): reintente más tarde"
            ));
        }
        Ok(g)
    }

    /// `waitfornewblock`: espera una punta distinta de la de ahora, o hasta `timeout`. Devuelve
    /// la punta del final.
    pub async fn wait_new_block(&self, timeout: Duration) -> Result<Tip, String> {
        let _g = self.reservar()?;
        let mut rx = self.subscribe();
        let start = *rx.borrow_and_update();
        let _ = tokio::time::timeout(timeout, rx.wait_for(|t| *t != start)).await;
        Ok(self.tip())
    }

    /// `waitforblockheight`: espera una punta de altura ≥ `height`, o hasta `timeout`. Devuelve
    /// la punta del final.
    pub async fn wait_height(&self, height: u64, timeout: Duration) -> Result<Tip, String> {
        let _g = self.reservar()?;
        let mut rx = self.subscribe();
        let _ = tokio::time::timeout(timeout, rx.wait_for(|t| t.height >= height)).await;
        Ok(self.tip())
    }
}

struct EsperaGuard<'a>(&'a AtomicUsize);

impl Drop for EsperaGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Plazo de `waitfor*` en milisegundos: sin él o 0, el máximo; nunca más que el máximo.
pub fn plazo(ms: Option<u64>) -> Duration {
    match ms {
        None | Some(0) => ESPERA_MAXIMA,
        Some(ms) => Duration::from_millis(ms).min(ESPERA_MAXIMA),
    }
}

/// Comando de `blocknotify`: en el TOML, una lista (`["/ruta/prog", "arg", "%s"]`) o un texto
/// que se separa por espacios (sin comillas ni nada de shell: `"/ruta/prog %s"`).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum ComandoToml {
    /// Texto separado por espacios.
    Texto(String),
    /// Programa y argumentos.
    Lista(Vec<String>),
}

/// Comando validado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comando {
    /// Opción de la configuración (`blocknotify` o `txnotify`), para los mensajes.
    pub nombre: &'static str,
    /// Programa (ruta absoluta).
    pub programa: PathBuf,
    /// Argumentos; `%s` se reemplaza por el id del bloque o de la tx.
    pub args: Vec<String>,
}

impl Comando {
    /// Valida el comando: no vacío, programa con ruta absoluta (no se busca en `PATH`, que el
    /// proceso no tiene) y `%s` en algún argumento.
    pub fn parse(nombre: &'static str, c: &ComandoToml) -> Result<Self, String> {
        let partes: Vec<String> = match c {
            ComandoToml::Texto(s) => s.split_whitespace().map(str::to_string).collect(),
            ComandoToml::Lista(v) => v.clone(),
        };
        let (prog, args) = partes
            .split_first()
            .ok_or_else(|| format!("{nombre} vacío"))?;
        let programa = PathBuf::from(prog);
        if !programa.is_absolute() {
            return Err(format!(
                "{nombre}: «{prog}» no es una ruta absoluta (el comando corre sin PATH y sin \
                 shell)"
            ));
        }
        if !args.iter().any(|a| a.contains("%s")) {
            return Err(format!("{nombre}: falta «%s» (el id) en los argumentos"));
        }
        Ok(Self {
            nombre,
            programa,
            args: args.to_vec(),
        })
    }

    /// Argumentos con `%s` reemplazado por `hash`.
    pub fn args_para(&self, hash: &Hash48) -> Vec<String> {
        let h = hash.to_string();
        self.args.iter().map(|a| a.replace("%s", &h)).collect()
    }
}

/// Ejecuta `cmd` una vez para `hash`: sin shell, entorno vacío, sin entrada, salida descartada,
/// muerto a los [`TIEMPO_MAXIMO`]. Devuelve si terminó bien.
pub async fn ejecutar(cmd: &Comando, hash: &Hash48) -> bool {
    let child = tokio::process::Command::new(&cmd.programa)
        .args(cmd.args_para(hash))
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            warn!(programa = %cmd.programa.display(), "{} no arrancó: {e}", cmd.nombre);
            return false;
        }
    };
    match tokio::time::timeout(TIEMPO_MAXIMO, child.wait()).await {
        Ok(Ok(s)) if s.success() => true,
        Ok(Ok(s)) => {
            warn!(programa = %cmd.programa.display(), %s, "{} terminó con error", cmd.nombre);
            false
        }
        Ok(Err(e)) => {
            warn!(programa = %cmd.programa.display(), "{}: {e}", cmd.nombre);
            false
        }
        Err(_) => {
            warn!(programa = %cmd.programa.display(), "{} tardó demasiado: se mata", cmd.nombre);
            let _ = child.kill().await;
            false
        }
    }
}

/// Tarea de `blocknotify`: por cada punta nueva, el comando con su id, como mucho
/// [`MAX_PROCESOS`] a la vez. Si las puntas llegan más rápido, se salta a la última.
pub fn spawn_blocknotify(avisos: &Avisos, cmd: Comando) -> tokio::task::JoinHandle<()> {
    let mut rx = avisos.subscribe();
    let permisos = Arc::new(Semaphore::new(MAX_PROCESOS));
    let cmd = Arc::new(cmd);
    tokio::spawn(async move {
        // `subscribe` ya dio por vista la punta de ahora: el primer aviso es la próxima, aunque
        // llegue antes de que arranque la tarea.
        while rx.changed().await.is_ok() {
            let Ok(permiso) = permisos.clone().acquire_owned().await else {
                break;
            };
            // Después de esperar el permiso: la punta más reciente.
            let tip = *rx.borrow_and_update();
            let cmd = cmd.clone();
            tokio::spawn(async move {
                let ok = ejecutar(&cmd, &tip.hash).await;
                debug!(altura = tip.height, ok, "blocknotify");
                drop(permiso);
            });
        }
    })
}

/// Avisos de `txnotify` en cola como mucho.
pub const MAX_COLA_TX: usize = 10_000;

/// Tarea de `txnotify`: el comando por cada tx de la cartera vigilada que entra en la mempool y
/// otra vez cuando se confirma, como mucho [`MAX_PROCESOS`] a la vez. Con la cola llena (más de
/// [`MAX_COLA_TX`]) se pierden avisos, con un mensaje en el registro.
pub fn spawn_txnotify(avisos: &Avisos, cmd: Comando) -> Option<tokio::task::JoinHandle<()>> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Hash48>(MAX_COLA_TX);
    avisos.txs.set(tx).ok()?;
    let permisos = Arc::new(Semaphore::new(MAX_PROCESOS));
    let cmd = Arc::new(cmd);
    Some(tokio::spawn(async move {
        while let Some(id) = rx.recv().await {
            let Ok(permiso) = permisos.clone().acquire_owned().await else {
                break;
            };
            let cmd = cmd.clone();
            tokio::spawn(async move {
                let ok = ejecutar(&cmd, &id).await;
                debug!(%id, ok, "txnotify");
                drop(permiso);
            });
        }
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn comando_sin_shell_y_con_ruta_absoluta() {
        let c = Comando::parse(
            "blocknotify",
            &ComandoToml::Texto("/usr/bin/curl -s http://x/%s".into()),
        )
        .unwrap();
        assert_eq!(c.programa, PathBuf::from("/usr/bin/curl"));
        let h = Hash48([0xab; 48]);
        assert_eq!(
            c.args_para(&h),
            vec!["-s".to_string(), format!("http://x/{h}")]
        );
        // Lista: un argumento con espacios o caracteres de shell pasa tal cual.
        let c = Comando::parse(
            "blocknotify",
            &ComandoToml::Lista(vec![
                "/bin/prog".into(),
                "a b; rm -rf /".into(),
                "%s".into(),
            ]),
        )
        .unwrap();
        assert_eq!(c.args_para(&h)[0], "a b; rm -rf /");
        for mal in [
            ComandoToml::Texto(String::new()),
            ComandoToml::Lista(Vec::new()),
            ComandoToml::Texto("curl %s".into()),
            ComandoToml::Texto("/bin/prog sin-hash".into()),
        ] {
            assert!(Comando::parse("blocknotify", &mal).is_err(), "{mal:?}");
        }
    }

    use quantic_consensus::ChainParams;
    use quantic_storage::MemoryStore;

    const T0: u64 = quantic_consensus::genesis::REGTEST_GENESIS_TIME;

    fn cadena() -> Chain {
        Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap()
    }

    fn minar(c: &mut Chain, n: u64) {
        for _ in 0..n {
            let t = T0 + (c.height() + 1) * 120;
            let b = c.mine_regtest_block(Hash48([1; 48]), t).unwrap();
            c.process_block(&b, t).unwrap();
        }
    }

    #[tokio::test]
    async fn esperas_de_bloque_nuevo_y_de_altura() {
        let mut c = cadena();
        let a = Avisos::new(&c);
        assert_eq!(a.tip().height, 0);
        // Sin cambios, la espera vence y devuelve la punta de ahora.
        let t = a.wait_new_block(Duration::from_millis(50)).await.unwrap();
        assert_eq!(t, Tip::of(&c));
        let a2 = a.clone();
        let nuevo = tokio::spawn(async move { a2.wait_new_block(ESPERA_MAXIMA).await });
        let a3 = a.clone();
        let altura = tokio::spawn(async move { a3.wait_height(3, ESPERA_MAXIMA).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        minar(&mut c, 1);
        a.tip_changed(&c);
        let t = nuevo.await.unwrap().unwrap();
        assert_eq!(t, Tip::of(&c));
        assert_eq!(t.height, 1);
        assert!(!altura.is_finished(), "la altura 3 todavía no llegó");
        minar(&mut c, 2);
        a.tip_changed(&c);
        assert_eq!(altura.await.unwrap().unwrap().height, 3);
        // Una altura ya alcanzada responde enseguida.
        let t = a.wait_height(2, ESPERA_MAXIMA).await.unwrap();
        assert_eq!(t.height, 3);
        assert_eq!(
            t.json()["hash"],
            serde_json::json!(c.tip().unwrap().id.to_string())
        );
    }

    #[tokio::test]
    async fn tope_de_esperas() {
        let c = cadena();
        let a = Avisos::new(&c);
        let mut h = Vec::new();
        for _ in 0..MAX_ESPERAS {
            let a = a.clone();
            h.push(tokio::spawn(async move {
                a.wait_new_block(Duration::from_millis(300)).await
            }));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let e = a
            .wait_new_block(Duration::from_millis(10))
            .await
            .unwrap_err();
        assert!(e.contains("demasiadas esperas"), "{e}");
        for x in h {
            assert!(x.await.unwrap().is_ok());
        }
        // Al terminar, se liberan.
        assert!(a.wait_new_block(Duration::from_millis(10)).await.is_ok());
    }

    /// El comando recibe el id del bloque como argumento y corre con el entorno vacío; uno que
    /// falla o no existe solo devuelve `false`.
    #[cfg(unix)]
    #[tokio::test]
    async fn comando_recibe_el_hash_sin_entorno() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("quantic-blocknotify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let out = d.join("out");
        let script = d.join("aviso.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{0}'\n/usr/bin/env >> '{0}.env'\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cmd = Comando::parse(
            "blocknotify",
            &ComandoToml::Lista(vec![script.display().to_string(), "%s".into()]),
        )
        .unwrap();
        let h = Hash48([0xcd; 48]);
        assert!(ejecutar(&cmd, &h).await);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), format!("{h}\n"));
        let env = std::fs::read_to_string(d.join("out.env")).unwrap();
        assert!(!env.contains("HOME=") && !env.contains("CARGO"), "{env}");
        // Falla o no existe: false, sin pánico.
        let falla =
            Comando::parse("blocknotify", &ComandoToml::Texto("/bin/false %s".into())).unwrap();
        assert!(!ejecutar(&falla, &h).await);
        let no_existe = Comando::parse(
            "blocknotify",
            &ComandoToml::Texto("/no/existe/prog %s".into()),
        )
        .unwrap();
        assert!(!ejecutar(&no_existe, &h).await);
        // Con la tarea: cada punta nueva llega al comando.
        let mut c = cadena();
        let a = Avisos::new(&c);
        std::fs::remove_file(&out).unwrap();
        let tarea = spawn_blocknotify(&a, cmd);
        minar(&mut c, 1);
        a.tip_changed(&c);
        let esperado = format!("{}\n", c.tip().unwrap().id);
        let t = std::time::Instant::now();
        while std::fs::read_to_string(&out).unwrap_or_default() != esperado {
            assert!(
                t.elapsed() < Duration::from_secs(10),
                "blocknotify no llegó"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tarea.abort();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn plazos() {
        assert_eq!(plazo(None), ESPERA_MAXIMA);
        assert_eq!(plazo(Some(0)), ESPERA_MAXIMA);
        assert_eq!(plazo(Some(1500)), Duration::from_millis(1500));
        assert_eq!(plazo(Some(u64::MAX)), ESPERA_MAXIMA);
    }
}
