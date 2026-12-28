//! Configuración (`quantic.toml`). Todo valor tiene un predeterminado seguro.
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

use quantic_consensus::{ChainParams, Network};
use serde::Deserialize;

/// Configuración del nodo.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// "mainnet" | "testnet" | "regtest".
    pub network: String,
    /// Carpeta de datos base. Mainnet usa la carpeta misma; testnet y regtest, su subcarpeta
    /// (`testnet/`, `regtest/`), como Bitcoin Core.
    pub datadir: PathBuf,
    /// Dirección P2P de escucha. Si falta: `0.0.0.0:<puerto P2P de la red>`.
    pub listen: Option<SocketAddr>,
    /// Dirección RPC. Si falta: `127.0.0.1:<puerto RPC de la red>`. Fuera de localhost solo
    /// con `rpc_allow_remote = true`.
    pub rpc_listen: Option<SocketAddr>,
    /// Permite un `rpc_listen` que no sea de loopback. El RPC no cifra: exponerlo es decisión
    /// explícita del operador (con túnel o cortafuegos), nunca un descuido del TOML.
    pub rpc_allow_remote: bool,
    /// Conexiones salientes (mínimo 10, no se puede bajar).
    pub outbound: usize,
    /// Nodos semilla adicionales (`ip`, `ip:puerto` o `host[:puerto]`).
    pub seeds: Vec<String>,
    /// Conectar **solo** a estas direcciones (pruebas): sin libreta ni semillas.
    pub connect: Vec<String>,
    /// Conexiones manuales permanentes; no cuentan en el límite de salientes.
    pub addnode: Vec<String>,
    /// Consultar las semillas DNS de la red (con DNSSEC) si no hay pares.
    pub dnsseed: bool,
    /// Usar la lista fija de respaldo si las semillas DNS no alcanzan.
    pub fixedseeds: bool,
    /// Poda: conservar solo los últimos N MB de bloques (0 = nodo archivo).
    pub prune_mb: u64,
    /// Tope de la mempool en MB.
    pub mempool_mb: usize,
    /// Guardar la mempool en `mempool.dat` al apagar y recargarla (revalidada) al arrancar.
    pub persistmempool: bool,
    /// Dirección que cobra los bloques de `getauxblock` sin dirección (minería fusionada).
    pub mining_address: Option<String>,
    /// Índice de transacciones: `getrawtransaction` sin id de bloque. Necesita todos los
    /// bloques (no se puede con `prune_mb`).
    pub txindex: bool,
    /// Índice de direcciones: `getaddress*` y `scanutxos`/`scanhistory` sin barrer la cadena.
    /// Necesita todos los bloques (no se puede con `prune_mb`).
    pub addrindex: bool,
    /// Cada cuántos segundos se anota en el registro la memoria del almacén (memtables, caché
    /// de bloques e índices de RocksDB). 0 = nunca. Es solo para diagnóstico.
    pub estadisticas_almacen_s: u64,
    /// Comando por cada punta nueva, sin shell y con el entorno vacío: `["/ruta/prog", "%s"]`
    /// o `"/ruta/prog %s"` (`%s` = id del bloque). Ver `docs/rpc.md`.
    pub blocknotify: Option<quantic_node::avisos::ComandoToml>,
    /// Comando por cada tx de la cartera vigilada (al entrar en la mempool y al confirmarse),
    /// con las mismas reglas que `blocknotify` (`%s` = txid).
    pub txnotify: Option<quantic_node::avisos::ComandoToml>,
    /// Usuarios del RPC además de la cookie: `usuario:sal$hmac` (HMAC-SHA256 de la contraseña
    /// con la sal; `quantic-cli rpcauth` los genera). Nunca la contraseña.
    pub rpcauth: Vec<String>,
    /// Métodos permitidos por usuario de `rpcauth`: `usuario:método,método`. Sin línea, todos.
    pub rpcwhitelist: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            network: "mainnet".into(),
            datadir: PathBuf::from("~/.quantic"),
            listen: None,
            rpc_listen: None,
            rpc_allow_remote: false,
            outbound: quantic_p2p::MIN_OUTBOUND,
            seeds: Vec::new(),
            connect: Vec::new(),
            addnode: Vec::new(),
            dnsseed: true,
            fixedseeds: true,
            prune_mb: 0,
            mempool_mb: 300,
            persistmempool: true,
            mining_address: None,
            txindex: false,
            estadisticas_almacen_s: 0,
            addrindex: false,
            blocknotify: None,
            txnotify: None,
            rpcauth: Vec::new(),
            rpcwhitelist: Vec::new(),
        }
    }
}

impl Config {
    /// Carga y aplica mínimos de seguridad.
    pub fn load(path: Option<&std::path::Path>) -> anyhow::Result<Self> {
        let mut c: Config = match path {
            Some(p) => toml::from_str(&std::fs::read_to_string(p)?)?,
            None => Config::default(),
        };
        c.datadir = expand_home(&c.datadir)?;
        c.outbound = c.outbound.max(quantic_p2p::MIN_OUTBOUND);
        // Poda mínima: 2 días de bloques de 8 MB, para poder deshacer reorganizaciones.
        if c.prune_mb != 0 {
            c.prune_mb = c.prune_mb.max(11_520);
        }
        Ok(c)
    }
}

/// Direcciones de escucha ya resueltas para la red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoints {
    /// P2P.
    pub listen: SocketAddr,
    /// RPC.
    pub rpc: SocketAddr,
}

/// Carpeta de datos de la red dentro de `base`.
pub fn network_datadir(base: &Path, n: Network) -> PathBuf {
    match n.data_subdir() {
        Some(sub) => base.join(sub),
        None => base.to_path_buf(),
    }
}

impl Config {
    /// Ajusta la configuración a la red: carpeta de datos propia y puertos por defecto de la
    /// red. Falla si un puerto es el de otra red, si P2P y RPC coinciden, o si el RPC escucha
    /// fuera de localhost sin `rpc_allow_remote = true`.
    pub fn for_network(&mut self, p: &ChainParams) -> anyhow::Result<Endpoints> {
        self.datadir = network_datadir(&self.datadir, p.network);
        let listen = self
            .listen
            .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], p.default_port)));
        let rpc = self
            .rpc_listen
            .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], p.rpc_port)));
        for (what, port) in [("listen", listen.port()), ("rpc_listen", rpc.port())] {
            for other in Network::ALL.into_iter().filter(|n| *n != p.network) {
                let o = ChainParams::for_network(other);
                if port == o.default_port || port == o.rpc_port {
                    anyhow::bail!(
                        "{what} usa el puerto {port}, que es de {}; {} usa {} (P2P) y {} (RPC). \
                         ¿Falta --network {} o sobra el puerto en el TOML?",
                        other.name(),
                        p.network.name(),
                        p.default_port,
                        p.rpc_port,
                        other.name()
                    );
                }
            }
        }
        if listen.port() == rpc.port() {
            anyhow::bail!("listen y rpc_listen usan el mismo puerto ({})", rpc.port());
        }
        if !rpc.ip().is_loopback() {
            if !self.rpc_allow_remote {
                anyhow::bail!(
                    "rpc_listen = {rpc} no es localhost: el RPC no va cifrado. Use 127.0.0.1 o \
                     ::1, o ponga rpc_allow_remote = true si de verdad lo quiere expuesto (detrás \
                     de un túnel o cortafuegos)"
                );
            }
            tracing::warn!(
                %rpc,
                "RPC fuera de localhost (rpc_allow_remote = true): el tráfico RPC no va cifrado"
            );
        }
        Ok(Endpoints { listen, rpc })
    }
}

/// Un nodo que ya podó no tiene los bloques viejos: no puede arrancar como archivo
/// (`prune_mb = 0`), porque se anunciaría con `NODE_NETWORK` sin poder servirlos.
pub fn check_prune_mode(prune_mb: u64, prune_height: u64) -> anyhow::Result<()> {
    if prune_mb == 0 && prune_height > 0 {
        anyhow::bail!(
            "la cadena está podada hasta la altura {prune_height}: no se puede arrancar como nodo \
             archivo (prune_mb = 0). Pon prune_mb ≥ 11520 o sincroniza desde cero con un \
             directorio de datos vacío"
        );
    }
    Ok(())
}

/// `txindex` y `addrindex` se reconstruyen desde los bloques: con poda no se puede.
pub fn check_index_mode(prune_mb: u64, txindex: bool, addrindex: bool) -> anyhow::Result<()> {
    if prune_mb > 0 && (txindex || addrindex) {
        anyhow::bail!(
            "txindex y addrindex necesitan todos los bloques: no se pueden usar con prune_mb = \
             {prune_mb}. Apague la poda (prune_mb = 0, nodo archivo) o los índices"
        );
    }
    Ok(())
}

/// Expande un `~` inicial con la carpeta del usuario. El sistema no lo hace por
/// nosotros: sin esto, `~/.quantic` crearía una carpeta llamada `~` en el directorio actual.
fn expand_home(path: &Path) -> anyhow::Result<PathBuf> {
    let Ok(rest) = path.strip_prefix("~") else {
        return Ok(path.to_path_buf());
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("datadir usa `~` pero no hay HOME definido; use una ruta absoluta")
        })?;
    Ok(PathBuf::from(home).join(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn podado_no_arranca_como_archivo() {
        assert!(check_prune_mode(0, 0).is_ok(), "archivo sin podar");
        assert!(check_prune_mode(11_520, 0).is_ok(), "podado nuevo");
        assert!(check_prune_mode(11_520, 500).is_ok(), "sigue podado");
        let e = check_prune_mode(0, 500).unwrap_err().to_string();
        assert!(e.contains("500") && e.contains("prune_mb"), "{e}");
    }

    fn cfg(toml_text: &str) -> Config {
        toml::from_str(toml_text).unwrap()
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn indices_apagados_por_defecto_y_sin_poda() {
        let c = Config::default();
        assert!(!c.txindex && !c.addrindex);
        let c = cfg("txindex = true\naddrindex = true\n");
        assert!(c.txindex && c.addrindex);
        assert!(check_index_mode(0, true, true).is_ok());
        assert!(check_index_mode(11_520, false, false).is_ok());
        for (t, a) in [(true, false), (false, true), (true, true)] {
            let e = check_index_mode(11_520, t, a).unwrap_err().to_string();
            assert!(
                e.contains("prune_mb") && e.contains("todos los bloques"),
                "{e}"
            );
        }
    }

    /// `mempool.dat` está activo por defecto y se puede apagar desde el TOML.
    #[test]
    fn mempool_persistente_se_puede_desactivar() {
        assert!(Config::default().persistmempool);
        assert!(cfg("").persistmempool);
        assert!(!cfg("persistmempool = false").persistmempool);
    }

    #[test]
    fn puertos_por_defecto_segun_la_red() {
        for (p, l, r) in [
            (ChainParams::mainnet(), 9733, 9734),
            (ChainParams::testnet(), 19733, 19734),
            (ChainParams::regtest(), 29733, 29734),
        ] {
            let mut c = Config::default();
            let e = c.for_network(&p).unwrap();
            assert_eq!(e.listen, SocketAddr::from(([0, 0, 0, 0], l)));
            assert_eq!(e.rpc, SocketAddr::from(([127, 0, 0, 1], r)));
        }
    }

    #[test]
    fn carpeta_de_datos_por_red() {
        let base = PathBuf::from("/datos/q");
        for (p, want) in [
            (ChainParams::mainnet(), "/datos/q"),
            (ChainParams::testnet(), "/datos/q/testnet"),
            (ChainParams::regtest(), "/datos/q/regtest"),
        ] {
            let mut c = Config {
                datadir: base.clone(),
                ..Config::default()
            };
            c.for_network(&p).unwrap();
            assert_eq!(c.datadir, PathBuf::from(want));
        }
    }

    #[test]
    fn puerto_de_otra_red_no_arranca() {
        // El puerto P2P de mainnet con --network testnet.
        let mut c = cfg(r#"listen = "0.0.0.0:9733""#);
        let e = c
            .for_network(&ChainParams::testnet())
            .unwrap_err()
            .to_string();
        assert!(e.contains("9733") && e.contains("mainnet"), "{e}");
        // El RPC de regtest en mainnet.
        let mut c = cfg(r#"rpc_listen = "127.0.0.1:29734""#);
        assert!(c.for_network(&ChainParams::mainnet()).is_err());
        // Un puerto propio (no de ninguna red) sí vale.
        let mut c = cfg(r#"listen = "0.0.0.0:18000""#);
        assert!(c.for_network(&ChainParams::testnet()).is_ok());
        // P2P y RPC en el mismo puerto, no.
        let mut c = cfg("listen = \"0.0.0.0:18000\"\nrpc_listen = \"127.0.0.1:18000\"");
        assert!(c.for_network(&ChainParams::testnet()).is_err());
    }

    #[test]
    fn rpc_remoto_solo_con_permiso_explicito() {
        let mut c = cfg(r#"rpc_listen = "0.0.0.0:9734""#);
        let e = c
            .for_network(&ChainParams::mainnet())
            .unwrap_err()
            .to_string();
        assert!(e.contains("rpc_allow_remote"), "{e}");
        let mut c = cfg(r#"rpc_listen = "192.168.1.5:9734""#);
        assert!(c.for_network(&ChainParams::mainnet()).is_err());
        let mut c = cfg("rpc_listen = \"0.0.0.0:9734\"\nrpc_allow_remote = true");
        assert!(c.for_network(&ChainParams::mainnet()).is_ok());
        // Loopback IPv6 no necesita permiso.
        let mut c = cfg(r#"rpc_listen = "[::1]:9734""#);
        assert!(c.for_network(&ChainParams::mainnet()).is_ok());
    }

    /// Los ejemplos de `config/` se leen con esta misma estructura (que rechaza campos
    /// desconocidos), son de su red y arrancan con los puertos de su red.
    #[test]
    fn ejemplos_de_config_por_red() {
        for (texto, p) in [
            (
                include_str!("../../../config/mainnet.toml.example"),
                ChainParams::mainnet(),
            ),
            (
                include_str!("../../../config/testnet.toml.example"),
                ChainParams::testnet(),
            ),
            (
                include_str!("../../../config/regtest.toml.example"),
                ChainParams::regtest(),
            ),
        ] {
            let mut c = cfg(texto);
            assert_eq!(c.network, p.network.name());
            assert_eq!(c.outbound, quantic_p2p::MIN_OUTBOUND);
            assert!(!c.rpc_allow_remote);
            let e = c.for_network(&p).unwrap();
            assert_eq!(e.listen.port(), p.default_port);
            assert_eq!(e.rpc, SocketAddr::from(([127, 0, 0, 1], p.rpc_port)));
        }
    }

    #[test]
    fn rutas_sin_tilde_no_cambian() {
        let p = PathBuf::from("/var/lib/quantic");
        assert_eq!(expand_home(&p).ok(), Some(p));
        let r = PathBuf::from("datos/~x");
        assert_eq!(expand_home(&r).ok(), Some(r));
    }

    #[test]
    fn tilde_se_expande_a_la_carpeta_del_usuario() {
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        else {
            return;
        };
        let got = expand_home(Path::new("~/.quantic")).ok();
        assert_eq!(got, Some(PathBuf::from(home).join(".quantic")));
        assert!(!got.is_some_and(|p| p.starts_with("~")));
    }
}
