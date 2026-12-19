//! Lo que comparten los servicios web que corren fuera del nodo (faucet y cartera web): la sección
//! `[servidor]` de su configuración, el acceso al nodo, el límite de peticiones por visitante y
//! las cabeceras de seguridad.
//!
//! Estos servicios **no funcionan en mainnet** y solo hablan con un RPC en loopback (directo o
//! por un túnel SSH), con un usuario de `rpcauth` limitado.
#![forbid(unsafe_code)]

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{Mutex, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, ensure};
use axum::{
    Json,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use quantic_cli::{
    rpc::{self, Rpc},
    secreto,
};
use quantic_consensus::{ChainParams, Network};
use serde::Deserialize;
use serde_json::json;
use zeroize::Zeroizing;

/// IP distintas que recuerda el límite de peticiones; más, se rechazan.
const MAX_IPS: usize = 20_000;

/// Hora Unix en segundos.
pub fn ahora() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Sección `[servidor]`, como está escrita. [`Self::comprobar`] la valida.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServidorToml {
    red: String,
    #[serde(default = "escuchar")]
    escuchar: SocketAddr,
    #[serde(default)]
    escuchar_fuera_de_localhost: bool,
    #[serde(default)]
    ip_de_cabecera: bool,
    rpc: Option<String>,
    rpc_usuario: String,
    rpc_contrasena_archivo: PathBuf,
    peticiones_por_minuto: Option<u32>,
}

fn escuchar() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8080))
}

/// Configuración común, ya comprobada.
#[derive(Clone)]
pub struct Servidor {
    /// Red: testnet o regtest, nunca mainnet.
    pub params: ChainParams,
    /// Dónde escucha.
    pub escuchar: SocketAddr,
    /// Peticiones por minuto y por IP.
    pub peticiones_por_minuto: u32,
    ip_de_cabecera: bool,
    rpc: String,
    rpc_usuario: String,
    rpc_contrasena_archivo: PathBuf,
}

impl ServidorToml {
    /// Comprueba la sección. `servicio` es el nombre para los mensajes y `peticiones`, el límite
    /// por minuto si no se dice otro.
    pub fn comprobar(self, servicio: &str, peticiones: u32) -> anyhow::Result<Servidor> {
        let red = match Network::from_name(&self.red) {
            Some(Network::Mainnet) => bail!(
                "{servicio} no funciona en mainnet: es para monedas sin valor, en testnet y regtest"
            ),
            Some(n) => n,
            None => bail!("red desconocida «{}»: use testnet o regtest", self.red),
        };
        let local = self.escuchar.ip().is_loopback();
        ensure!(
            local || self.escuchar_fuera_de_localhost,
            "escuchar = {}: {servicio} no cifra (HTTP). Póngalo en 127.0.0.1 detrás de un proxy \
             con TLS o, si acepta el riesgo, escuchar_fuera_de_localhost = true",
            self.escuchar
        );
        ensure!(
            !self.ip_de_cabecera || local,
            "ip_de_cabecera solo vale escuchando en loopback: si no, cualquiera inventaría su IP"
        );
        let params = ChainParams::for_network(red);
        let rpc = self.rpc.unwrap_or_else(|| rpc::url_por_defecto(&params));
        rpc::comprobar_url(&rpc, false)?;
        let peticiones_por_minuto = self.peticiones_por_minuto.unwrap_or(peticiones);
        ensure!(
            (1..=1_000).contains(&peticiones_por_minuto),
            "peticiones_por_minuto: de 1 a 1000"
        );
        Ok(Servidor {
            params,
            escuchar: self.escuchar,
            peticiones_por_minuto,
            ip_de_cabecera: self.ip_de_cabecera,
            rpc,
            rpc_usuario: self.rpc_usuario,
            rpc_contrasena_archivo: self.rpc_contrasena_archivo,
        })
    }
}

impl Servidor {
    /// Cliente RPC, con la contraseña de su archivo privado (0600).
    pub fn rpc(&self) -> anyhow::Result<Rpc> {
        let c = secreto::leer_archivo_privado(&self.rpc_contrasena_archivo)?;
        Rpc::con_usuario(
            self.rpc.clone(),
            self.rpc_usuario.clone(),
            Zeroizing::new(c.trim().to_string()),
        )
    }

    /// Exige que el nodo sea de la red configurada y no esté en modo seguro.
    pub async fn comprobar_nodo(&self, rpc: &Rpc) -> anyhow::Result<()> {
        let i = rpc.call("getblockchaininfo", vec![]).await?;
        let suya = i["network"].as_str().unwrap_or("?");
        ensure!(
            suya == format!("{:?}", self.params.network),
            "el nodo es de {suya} y la configuración de {}: no se usa",
            self.params.network.name()
        );
        ensure!(
            i["safe_mode"] == json!(false),
            "el nodo está en modo seguro"
        );
        Ok(())
    }
}

/// Respuesta de error para el visitante, en JSON y sin detalles del nodo ni del servidor.
#[derive(Debug)]
pub struct Error(pub StatusCode, pub &'static str);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

/// Límite de peticiones por visitante en cada minuto. Las IP solo están en memoria y se olvidan
/// al cambiar el minuto.
pub struct Visitantes {
    ip_de_cabecera: bool,
    maximo: u32,
    cuenta: Mutex<(u64, HashMap<Vec<u8>, u32>)>,
}

/// Lo que identifica a un visitante: la IPv4, o los primeros 64 bits de la IPv6 (lo que recibe
/// un solo cliente).
pub fn bytes_ip(ip: IpAddr) -> Vec<u8> {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.octets().to_vec(),
        IpAddr::V6(v6) => v6.octets()[..8].to_vec(),
    }
}

impl Visitantes {
    /// Con los límites de `s`.
    pub fn new(s: &Servidor) -> Self {
        Self {
            ip_de_cabecera: s.ip_de_cabecera,
            maximo: s.peticiones_por_minuto,
            cuenta: Mutex::default(),
        }
    }

    /// IP de quien pide, después de contar su petición.
    pub fn contar(&self, par: SocketAddr, h: &HeaderMap) -> Result<IpAddr, Error> {
        self.contar_en(ahora() / 60, par, h)
    }

    fn contar_en(&self, minuto: u64, par: SocketAddr, h: &HeaderMap) -> Result<IpAddr, Error> {
        let ip = if self.ip_de_cabecera {
            // La última es la que agregó el proxy de esta máquina; las anteriores las escribe
            // quien quiera.
            h.get_all("x-forwarded-for")
                .iter()
                .next_back()
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .and_then(|v| v.trim().parse().ok())
                .ok_or(Error(StatusCode::BAD_REQUEST, "Falta la IP del visitante."))?
        } else {
            par.ip()
        };
        let quien = bytes_ip(ip);
        let mut c = self.cuenta.lock().unwrap_or_else(PoisonError::into_inner);
        if c.0 != minuto {
            *c = (minuto, HashMap::new());
        }
        let lleno = c.1.len() >= MAX_IPS && !c.1.contains_key(&quien);
        if !lleno {
            let n = c.1.entry(quien).or_insert(0);
            *n = n.saturating_add(1);
            if *n <= self.maximo {
                return Ok(ip);
            }
        }
        Err(Error(
            StatusCode::TOO_MANY_REQUESTS,
            "Demasiadas peticiones. Espere un minuto.",
        ))
    }
}

/// Pone las cabeceras de seguridad en una respuesta. `csp`: su `Content-Security-Policy`.
pub fn cabeceras(mut r: Response, csp: &'static str) -> Response {
    for (k, v) in [
        (header::CONTENT_SECURITY_POLICY, csp),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::CACHE_CONTROL, "no-store"),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
    ] {
        r.headers_mut().insert(k, HeaderValue::from_static(v));
    }
    r
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn con(red: &str, extra: &str) -> anyhow::Result<Servidor> {
        toml::from_str::<ServidorToml>(&format!(
            "red = '{red}'\nrpc_usuario = 'u'\nrpc_contrasena_archivo = 'c'\n{extra}"
        ))?
        .comprobar("la prueba", 10)
    }

    fn error(red: &str, extra: &str) -> String {
        con(red, extra).err().unwrap().to_string()
    }

    #[test]
    fn valores_por_defecto_seguros() {
        let s = con("testnet", "").unwrap();
        assert_eq!(s.params.network, Network::Testnet);
        assert_eq!(s.escuchar.to_string(), "127.0.0.1:8080");
        assert_eq!(s.rpc, "http://127.0.0.1:19734");
        assert!(!s.ip_de_cabecera);
    }

    #[test]
    fn mainnet_y_lo_inseguro_no_arrancan() {
        assert!(error("mainnet", "").contains("no funciona en mainnet"));
        assert!(error("Testnet", "").contains("red desconocida"));
        assert!(error("", "").contains("red desconocida"));
        for (extra, parte) in [
            ("escuchar = '0.0.0.0:8080'", "no cifra"),
            (
                "escuchar = '0.0.0.0:80'\nescuchar_fuera_de_localhost = true\nip_de_cabecera = true",
                "inventaría su IP",
            ),
            ("rpc = 'http://10.0.0.1:19734'", "sin cifrar"),
            ("peticiones_por_minuto = 0", "peticiones_por_minuto"),
            ("inventado = 1", "inventado"),
        ] {
            let e = error("testnet", extra);
            assert!(e.contains(parte), "{extra}: {e}");
        }
    }

    #[test]
    fn cuenta_por_visitante_y_por_minuto() {
        let par = "127.0.0.1:5".parse().unwrap();
        let h = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-forwarded-for", v.parse().unwrap());
            h
        };
        let mut s = con(
            "regtest",
            "ip_de_cabecera = true\npeticiones_por_minuto = 2",
        )
        .unwrap();
        let v = Visitantes::new(&s);
        let pide = |m, x: &str| v.contar_en(m, par, &h(x)).map_err(|e| e.0.as_u16());
        // Solo cuenta la última IP: cambiar las anteriores no sirve.
        assert_eq!(
            pide(1, "8.8.8.8, 192.0.2.1").unwrap().to_string(),
            "192.0.2.1"
        );
        assert!(pide(1, "9.9.9.9,192.0.2.1").is_ok());
        assert_eq!(pide(1, "7.7.7.7,192.0.2.1"), Err(429));
        assert!(pide(1, "192.0.2.2").is_ok());
        assert!(pide(2, "192.0.2.1").is_ok());
        assert_eq!(pide(2, "no es una ip"), Err(400));
        assert_eq!(v.contar_en(2, par, &HeaderMap::new()).unwrap_err().0, 400);
        // Sin la opción, la cabecera se ignora.
        s.ip_de_cabecera = false;
        let ip = Visitantes::new(&s).contar_en(1, par, &h("192.0.2.1"));
        assert_eq!(ip.unwrap(), par.ip());
    }

    #[test]
    fn una_ipv6_cuenta_por_su_red_64() {
        let b = |s: &str| bytes_ip(s.parse().unwrap());
        assert_eq!(b("2001:db8:1:2::1"), b("2001:db8:1:2:ffff::9"));
        assert_ne!(b("2001:db8:1:2::1"), b("2001:db8:1:3::1"));
        assert_eq!(b("::ffff:192.0.2.1"), b("192.0.2.1"));
    }
}
