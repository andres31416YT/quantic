//! Resolvedor de semillas con validación DNSSEC (`hickory-resolver`, backend `ring`).
//!
//! Con la validación activa, `hickory` no falla ante un dominio sin firmar: devuelve los
//! registros marcados `Insecure`. Por eso cada registro se entrega con su prueba y
//! [`crate::bootstrap::accept_answers`] descarta la respuesta si alguno no es `Secure`.
use std::{net::SocketAddr, sync::Arc};

use hickory_resolver::{
    TokioResolver,
    config::{ConnectionConfig, NameServerConfig, ResolverConfig},
    net::runtime::TokioRuntimeProvider,
    proto::{dnssec::TrustAnchors, rr::RData},
};

use crate::bootstrap::{DnsAnswer, ResolveFuture, SeedResolver};

/// Resolvedor con DNSSEC.
pub struct HickorySeedResolver {
    inner: TokioResolver,
}

impl HickorySeedResolver {
    /// Usa los servidores del sistema (`/etc/resolv.conf`) y las anclas de confianza de la raíz.
    pub fn system() -> Result<Self, String> {
        let mut b = TokioResolver::builder_tokio().map_err(|e| e.to_string())?;
        b.options_mut().validate = true;
        Ok(Self {
            inner: b.build().map_err(|e| e.to_string())?,
        })
    }

    /// Usa un servidor concreto y, opcionalmente, un ancla de confianza propia (pruebas y
    /// redes privadas). Con ancla, valida contra ella; sin ancla, contra la raíz.
    pub fn with_server(server: SocketAddr, anchors: Option<TrustAnchors>) -> Result<Self, String> {
        let mut udp = ConnectionConfig::udp();
        udp.port = server.port();
        let mut tcp = ConnectionConfig::tcp();
        tcp.port = server.port();
        let mut ns = NameServerConfig::udp_and_tcp(server.ip());
        ns.connections = vec![udp, tcp];
        let cfg = ResolverConfig::from_name_servers(vec![ns]);
        let mut b = TokioResolver::builder_with_config(cfg, TokioRuntimeProvider::default());
        b.options_mut().validate = true;
        if let Some(a) = anchors {
            b = b.with_trust_anchor(Arc::new(a));
        }
        Ok(Self {
            inner: b.build().map_err(|e| e.to_string())?,
        })
    }
}

impl SeedResolver for HickorySeedResolver {
    fn resolve<'a>(&'a self, host: &'a str) -> ResolveFuture<'a> {
        Box::pin(async move {
            let lookup = self
                .inner
                .lookup_ip(host)
                .await
                .map_err(|e| e.to_string())?;
            Ok(lookup
                .as_lookup()
                .answers()
                .iter()
                .filter_map(|r| {
                    let ip = match &r.data {
                        RData::A(a) => std::net::IpAddr::V4(a.0),
                        RData::AAAA(a) => std::net::IpAddr::V6(a.0),
                        _ => return None,
                    };
                    Some(DnsAnswer {
                        ip,
                        secure: r.proof.is_secure(),
                    })
                })
                .collect())
        })
    }
}
