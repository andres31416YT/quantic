//! Configuración (TOML). Lo que falta toma un valor seguro; lo que no se entiende no arranca.
use std::path::{Path, PathBuf};

use anyhow::{Context, bail, ensure};
use quantic_cli::{monto::parse_qtic, secreto};
use quantic_consensus::Network;
use quantic_web::{Servidor, ServidorToml};
use serde::Deserialize;
use zeroize::Zeroizing;

/// Variable de entorno con la frase del faucet (alternativa a `frase_archivo`).
pub const ENV_FRASE: &str = "QUANTIC_FAUCET_FRASE";
/// Espera mínima entre dos envíos a la misma dirección o IP.
pub const HORAS_MINIMAS: u64 = 24;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toml {
    servidor: ServidorToml,
    frase_archivo: Option<PathBuf>,
    estado: PathBuf,
    monto: String,
    tope_diario: String,
    reserva_minima: String,
    #[serde(default = "horas")]
    horas_entre_envios: u64,
    #[serde(default = "si")]
    captcha: bool,
    #[serde(default = "bits")]
    captcha_bits: u32,
}

fn horas() -> u64 {
    HORAS_MINIMAS
}
fn si() -> bool {
    true
}
fn bits() -> u32 {
    20
}

/// Configuración comprobada. No implementa `Debug`: no hay forma de imprimirla entera.
#[derive(Clone)]
pub struct Config {
    /// Red, dónde escucha y acceso al nodo.
    pub servidor: Servidor,
    /// Archivo 0600 con la frase; si falta, [`ENV_FRASE`].
    pub frase_archivo: Option<PathBuf>,
    /// Carpeta donde se guardan los topes.
    pub estado: PathBuf,
    /// Monto de cada envío (quanta).
    pub monto: u64,
    /// Tope repartido en 24 h (quanta).
    pub tope_diario: u64,
    /// Lo que siempre queda en la cartera (quanta).
    pub reserva_minima: u64,
    /// Espera entre envíos a la misma dirección o IP (segundos).
    pub espera: u64,
    /// ¿Se exige la prueba de trabajo del navegador?
    pub captcha: bool,
    /// Su dificultad, en bits.
    pub captcha_bits: u32,
}

impl Config {
    /// Lee y comprueba `ruta`.
    pub fn leer(ruta: &Path) -> anyhow::Result<Self> {
        let texto = std::fs::read_to_string(ruta)
            .with_context(|| format!("no se pudo leer {}", ruta.display()))?;
        Self::de_texto(&texto)
    }

    /// Comprueba una configuración en TOML.
    pub fn de_texto(texto: &str) -> anyhow::Result<Self> {
        let t: Toml = toml::from_str(texto)?;
        // 10 peticiones por minuto: un pedido normal hace dos.
        let servidor = t.servidor.comprobar("el faucet", 10)?;
        let red = servidor.params.network;
        let monto_de =
            |campo: &str, s: &str| parse_qtic(s).map_err(|e| anyhow::anyhow!("{campo}: {e}"));
        let monto = monto_de("monto", &t.monto)?;
        let tope_diario = monto_de("tope_diario", &t.tope_diario)?;
        let reserva_minima = monto_de("reserva_minima", &t.reserva_minima)?;
        ensure!(tope_diario >= monto, "tope_diario es menor que monto");
        ensure!(
            (HORAS_MINIMAS..=24 * 365).contains(&t.horas_entre_envios),
            "horas_entre_envios: como mínimo {HORAS_MINIMAS}"
        );
        ensure!(
            t.captcha || red == Network::Regtest,
            "captcha = false solo se permite en regtest"
        );
        let minimo = if red == Network::Regtest { 1 } else { 16 };
        ensure!(
            (minimo..=28).contains(&t.captcha_bits),
            "captcha_bits: de {minimo} a 28"
        );
        Ok(Self {
            servidor,
            frase_archivo: t.frase_archivo,
            estado: t.estado,
            monto,
            tope_diario,
            reserva_minima,
            espera: t.horas_entre_envios * 3_600,
            captcha: t.captcha,
            captcha_bits: t.captcha_bits,
        })
    }

    /// Frase del faucet: del archivo (0600 o 0400, del mismo usuario) o de [`ENV_FRASE`].
    pub fn frase(&self) -> anyhow::Result<Zeroizing<String>> {
        let entorno = std::env::var(ENV_FRASE).ok().map(Zeroizing::new);
        let f = match (&self.frase_archivo, entorno) {
            (Some(_), Some(_)) => {
                bail!("la frase está en frase_archivo y en {ENV_FRASE}: deje solo una")
            }
            (Some(p), None) => secreto::leer_archivo_privado(p)?,
            (None, Some(e)) => e,
            (None, None) => bail!("falta la frase: frase_archivo o {ENV_FRASE}"),
        };
        Ok(Zeroizing::new(f.trim().to_string()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn con(red: &str, extra: &str) -> anyhow::Result<Config> {
        Config::de_texto(&format!(
            "estado = 'e'\nmonto = '1'\ntope_diario = '10'\nreserva_minima = '5'\n{extra}\n\
             [servidor]\nred = '{red}'\nrpc_usuario = 'faucet'\nrpc_contrasena_archivo = 'c'"
        ))
    }

    fn error(red: &str, extra: &str) -> String {
        con(red, extra).err().unwrap().to_string()
    }

    /// El ejemplo que se publica vale tal cual.
    #[test]
    fn el_ejemplo_es_valido() {
        let c = Config::de_texto(include_str!("../faucet.testnet.toml.example")).unwrap();
        assert_eq!(c.servidor.params.network, Network::Testnet);
        assert!(c.captcha);
    }

    #[test]
    fn valores_por_defecto_y_limites() {
        let c = con("testnet", "").unwrap();
        assert_eq!((c.espera, c.captcha, c.captcha_bits), (86_400, true, 20));
        assert_eq!(c.servidor.peticiones_por_minuto, 10);
        assert!(error("mainnet", "").contains("no funciona en mainnet"));
        for (extra, parte) in [
            ("horas_entre_envios = 23", "como mínimo 24"),
            ("captcha = false", "solo se permite en regtest"),
            ("captcha_bits = 8", "captcha_bits"),
            ("inventado = 1", "inventado"),
        ] {
            let e = error("testnet", extra);
            assert!(e.contains(parte), "{extra}: {e}");
        }
        assert!(!con("regtest", "captcha = false").unwrap().captcha);
        let e = Config::de_texto(
            "estado='e'\nmonto='2'\ntope_diario='1'\nreserva_minima='1'\n[servidor]\n\
             red='regtest'\nrpc_usuario='f'\nrpc_contrasena_archivo='c'",
        );
        assert!(e.err().unwrap().to_string().contains("menor que monto"));
    }
}
