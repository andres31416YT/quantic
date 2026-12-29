//! Parámetros por red, fijados el 5-dic-2026 (S1–S13 en la especificación). Solo S4, los
//! custodios de checkpoints, sigue abierto hasta la ceremonia de génesis: sus datos, y los de
//! las semillas, se generan en [`crate::lanzamiento`]. La prueba `parametros_congelados` fija
//! cada valor: cambiar uno obliga a cambiarla a propósito.
use std::net::SocketAddr;

use quantic_crypto::slhdsa;
use ruint::aliases::U256;

use crate::lanzamiento;

/// Red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    /// Red principal.
    Mainnet,
    /// Red de pruebas pública.
    Testnet,
    /// Red local de pruebas (dificultad mínima, bloques a demanda).
    Regtest,
}

impl Network {
    /// Las tres redes.
    pub const ALL: [Network; 3] = [Network::Mainnet, Network::Testnet, Network::Regtest];

    /// Nombre de la red, como se escribe en `--network` y en el TOML.
    pub fn name(self) -> &'static str {
        match self {
            Network::Mainnet => "mainnet",
            Network::Testnet => "testnet",
            Network::Regtest => "regtest",
        }
    }

    /// Red por su nombre (`mainnet`, `testnet` o `regtest`).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|n| n.name() == name)
    }

    /// Subcarpeta de datos dentro de `datadir`, como en Bitcoin Core: mainnet usa la carpeta
    /// misma y las redes de prueba una propia, así nunca comparten cadena, pares, prohibidos ni
    /// cookie RPC.
    pub fn data_subdir(self) -> Option<&'static str> {
        match self {
            Network::Mainnet => None,
            Network::Testnet => Some("testnet"),
            Network::Regtest => Some("regtest"),
        }
    }
}

/// Custodio de checkpoints: llaves ML-DSA-87 y SLH-DSA-SHA2-256s.
#[derive(Clone, Debug)]
pub struct CheckpointSigner {
    /// Llave ML-DSA-87.
    pub mldsa_pk: Vec<u8>,
    /// Llave SLH-DSA-SHA2-256s.
    pub slh_pk: Vec<u8>,
}

/// Parámetros de consenso y red.
#[derive(Clone, Debug)]
pub struct ChainParams {
    /// Red.
    pub network: Network,
    /// Bytes mágicos al inicio de cada mensaje P2P.
    pub magic: [u8; 4],
    /// Puerto P2P. S2: 9733 / 19733 / 29733.
    pub default_port: u16,
    /// Puerto RPC por defecto (solo en 127.0.0.1): el P2P + 1, 9734 / 19734 / 29734. Fijo aquí
    /// y no calculado, para que una prueba compruebe que no choca con ningún otro puerto.
    pub rpc_port: u16,
    /// Prefijo Bech32m de direcciones. S2: libres en SLIP-0173. Mainnet 88 caracteres, pruebas 89;
    /// Bech32m solo garantiza detectar errores hasta 90.
    pub hrp: &'static str,
    /// Intervalo objetivo entre bloques, segundos.
    pub target_spacing: u64,
    /// Vida media de ASERT, segundos (S7).
    pub asert_half_life: u64,
    /// Vida media de ASERT en la fase de arranque (bloques 1 a `asert_launch_height`).
    pub asert_launch_half_life: u64,
    /// Último bloque de la fase de arranque; 0 = sin fase de arranque. Ver
    /// [`crate::pow::AsertAnchor`].
    pub asert_launch_height: u64,
    /// Objetivo inicial de ASERT (ancla de la fase de arranque). `None`: los `bits` del génesis.
    /// No cambia `pow_limit_bits`: el génesis se sigue minando con el límite.
    pub asert_anchor_bits: Option<u32>,
    /// Objetivo máximo (dificultad mínima) en formato compacto.
    pub pow_limit_bits: u32,
    /// Sin ajuste de dificultad: todo bloque usa `pow_limit_bits`. **Solo regtest**, para minar
    /// a demanda sin que ASERT endurezca la red local.
    pub pow_no_retarget: bool,
    /// Límite inferior del bloque adaptativo, bytes.
    pub min_block_bytes: u64,
    /// Límite superior del bloque adaptativo, bytes.
    pub max_block_bytes: u64,
    /// Ventana de la mediana de tamaños (720 bloques = 24 h).
    pub block_median_window: usize,
    /// Trabajo mínimo de una cadena para guardar sus encabezados sin presincronizar
    /// (anti-DoS de encabezados de poco trabajo). También marca el fin de la descarga inicial.
    pub min_chainwork: U256,
    /// Profundidad máxima de reorganización automática.
    pub max_reorg_depth: u64,
    /// Bloques antes de poder gastar una coinbase.
    pub coinbase_maturity: u64,
    /// Permite varias salientes al mismo grupo /16 y direcciones locales. **Solo regtest**, para
    /// probar varios nodos en 127.0.0.1; en mainnet y testnet rige el máximo de 2 por grupo.
    pub allow_same_netgroup: bool,
    /// Semillas DNS (dominios con DNSSEC). Se consultan todas al arrancar sin pares.
    pub dns_seeds: &'static [&'static str],
    /// Lista fija de respaldo, si las semillas DNS no responden en 60 s.
    pub fixed_seeds: &'static [SocketAddr],
    /// Etiqueta que la coinbase de Bitcoin incluye antes del id de bloque (AuxPoW).
    pub auxpow_tag: &'static [u8],
    /// Custodios de checkpoints.
    pub checkpoint_signers: Vec<CheckpointSigner>,
    /// Firmas necesarias (5 de 7).
    pub checkpoint_threshold: usize,
    /// Cada cuántos bloques hay checkpoint (30 = cada hora).
    pub checkpoint_interval: u64,
    /// Validez de un checkpoint (262 800 bloques ≈ 1 año).
    pub checkpoint_validity: u64,
    /// Bloques que un commit debe tener antes de su reveal (S8).
    pub reveal_delay: u64,
    /// Altura desde la que rige la válvula de emergencia (C12, C13). `None` en todas las redes:
    /// el mecanismo de activación todavía no está definido (requiere su propia QIP). Solo las
    /// pruebas lo cambian.
    pub emergency_from_height: Option<u64>,
    /// Conjunto SLH-DSA de la hoja de recuperación estándar (S6).
    pub recovery_params: slhdsa::Params,
    /// Tipo de moneda (SLIP-0044) de la ruta de la cartera `m/"QTC-WALLET-v1"/moneda/…`. No es consenso.
    pub bip44_coin_type: u32,
}

impl ChainParams {
    /// Parámetros de una red.
    pub fn for_network(n: Network) -> Self {
        match n {
            Network::Mainnet => Self::mainnet(),
            Network::Testnet => Self::testnet(),
            Network::Regtest => Self::regtest(),
        }
    }

    /// Parámetros por nombre de red (`mainnet`, `testnet` o `regtest`).
    pub fn from_name(name: &str) -> Option<Self> {
        Network::from_name(name).map(Self::for_network)
    }

    /// Parámetros de la red principal.
    pub fn mainnet() -> Self {
        Self {
            network: Network::Mainnet,
            magic: *b"QTI\x01",
            default_port: 9733,
            rpc_port: 9734,
            hrp: "qt",
            target_spacing: 120,
            // S7: 12 h = 360 bloques, mismo orden en bloques que ASERT de BCH (288). Recupera la
            // cadena ~4 veces más rápido si un pool deja la minería fusionada.
            asert_half_life: 12 * 3600,
            // Dificultad inicial (decisión del 16-dic-2026, `docs/dificultad-inicial.md`): vida
            // media de 1 h durante los primeros 2 160 bloques (3 días). La simulación equilibra
            // el peor caso (testnet, 1 000 EH/s desde el bloque 1) en el bloque ~1 509: queda
            // ~43 % de margen, y la fase en que la hora pesa más dura solo 3 días.
            asert_launch_half_life: 3600,
            asert_launch_height: 2_160,
            // Ancla de 1 PH/s: bloques de 120 s con 10¹⁵ H/s (dificultad ≈ 2,8·10⁷).
            asert_anchor_bits: Some(0x1a00_99b9),
            pow_limit_bits: 0x1d00_ffff,
            pow_no_retarget: false,
            min_block_bytes: 4_000_000,
            max_block_bytes: 8_000_000,
            block_median_window: 720,
            // Decidido: 0 hasta el génesis (sin cadena no hay trabajo que fijar). Después del
            // lanzamiento se fija en cada versión con el trabajo de la cadena real. Con 0 no hay
            // presincronización.
            min_chainwork: U256::ZERO,
            max_reorg_depth: 20,
            coinbase_maturity: 100,
            allow_same_netgroup: false,
            // Datos generados en `lanzamiento/mainnet/` (PENDIENTE(usuario) hasta el plan de
            // infraestructura). Un binario de producción no arranca sin 3 semillas DNS y 6 fijas
            // (`lanzamiento::minimos_semillas`).
            dns_seeds: lanzamiento::mainnet::DNS_SEEDS,
            fixed_seeds: lanzamiento::mainnet::FIXED_SEEDS,
            auxpow_tag: b"QNTCBLK:",
            // S4: datos generados en la ceremonia de génesis (`lanzamiento/mainnet/`).
            checkpoint_signers: lanzamiento::signers(lanzamiento::mainnet::CUSTODIOS),
            checkpoint_threshold: 5,
            checkpoint_interval: 30,
            checkpoint_validity: 262_800,
            // S8: debe ser mayor que max_reorg_depth (20), así nadie puede meter un reveal rival
            // reorganizando.
            reveal_delay: 21,
            emergency_from_height: None,
            // S6: categoría 5, igual que la hoja A y los checkpoints.
            recovery_params: slhdsa::Params::Sha2_256s,
            // "QTIC" en ASCII (0x51544943). El 9733 lo pidió otra moneda que ya tiene usuarios
            // (satoshilabs/slips#2142). Registro en SLIP-0044 pedido (issue #15); si el registro
            // asigna otro número, se cambia aquí antes del génesis.
            bip44_coin_type: 1_364_478_275,
        }
    }
    /// Red de pruebas.
    pub fn testnet() -> Self {
        Self {
            network: Network::Testnet,
            magic: *b"QTI\x02",
            default_port: 19733,
            rpc_port: 19734,
            hrp: "tqt",
            // Datos propios de testnet (custodios de prueba y semillas): `lanzamiento/testnet/`.
            dns_seeds: lanzamiento::testnet::DNS_SEEDS,
            fixed_seeds: lanzamiento::testnet::FIXED_SEEDS,
            checkpoint_signers: lanzamiento::signers(lanzamiento::testnet::CUSTODIOS),
            // Como en BIP-44: todas las redes de prueba usan 1.
            bip44_coin_type: 1,
            // Sin ancla: arranca en `pow_limit` (monedas sin valor y hashrate de testnet4
            // incierto); la fase de arranque de 1 h limita lo regalado.
            asert_anchor_bits: None,
            ..Self::mainnet()
        }
    }
    /// Regtest: dificultad mínima, sin checkpoints.
    pub fn regtest() -> Self {
        Self {
            network: Network::Regtest,
            magic: *b"QTI\x03",
            default_port: 29733,
            rpc_port: 29734,
            hrp: "rqt",
            pow_limit_bits: 0x207f_ffff,
            pow_no_retarget: true,
            asert_launch_height: 0,
            asert_anchor_bits: None,
            checkpoint_threshold: 0,
            allow_same_netgroup: true,
            dns_seeds: &[],
            fixed_seeds: &[],
            checkpoint_signers: Vec::new(),
            bip44_coin_type: 1,
            ..Self::mainnet()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Los seis puertos por defecto (P2P y RPC de las tres redes) son distintos: dos redes en
    /// la misma máquina nunca se pisan, y el RPC es el P2P + 1.
    #[test]
    fn puertos_por_defecto_no_chocan() {
        let mut all = Vec::new();
        for n in Network::ALL {
            let p = ChainParams::for_network(n);
            assert_eq!(p.network, n);
            assert_eq!(p.rpc_port, p.default_port + 1, "{n:?}");
            all.push(p.default_port);
            all.push(p.rpc_port);
        }
        let mut uniq = all.clone();
        uniq.sort_unstable();
        uniq.dedup();
        assert_eq!(uniq.len(), all.len(), "puertos repetidos: {all:?}");
        assert_eq!(all, [9733, 9734, 19733, 19734, 29733, 29734]);
    }

    #[test]
    fn nombres_y_subcarpetas() {
        for n in Network::ALL {
            assert_eq!(Network::from_name(n.name()), Some(n));
            assert_eq!(ChainParams::from_name(n.name()).map(|p| p.network), Some(n));
        }
        assert_eq!(Network::from_name("Mainnet"), None);
        assert_eq!(Network::Mainnet.data_subdir(), None);
        assert_eq!(Network::Testnet.data_subdir(), Some("testnet"));
        assert_eq!(Network::Regtest.data_subdir(), Some("regtest"));
    }

    /// Un reveal rival solo podría entrar reorganizando más allá del commit; con
    /// `reveal_delay > max_reorg_depth` esa reorganización la rechaza el propio consenso.
    #[test]
    fn reveal_delay_mayor_que_reorg() {
        for p in [
            ChainParams::mainnet(),
            ChainParams::testnet(),
            ChainParams::regtest(),
        ] {
            assert!(
                p.reveal_delay > p.max_reorg_depth,
                "{:?}: reveal_delay {} <= max_reorg_depth {}",
                p.network,
                p.reveal_delay,
                p.max_reorg_depth
            );
        }
    }
}
