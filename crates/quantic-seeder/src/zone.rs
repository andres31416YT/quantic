//! Zona DNS autoritativa firmada con DNSSEC.
//!
//! La zona se reconstruye y se firma entera en cada refresco con una selección al azar de nodos
//! buenos; cada consulta se responde de la zona ya firmada. Firmar por consulta permitiría a
//! cualquiera gastar CPU del servidor con consultas baratas; así el costo es fijo.
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};

use hickory_proto::{
    dnssec::{DnssecSigner, SigningKey, crypto::Ed25519SigningKey, rdata::DNSKEY},
    rr::{
        Name, RData, Record,
        rdata::{A, AAAA, NS, SOA},
    },
};
use hickory_server::{
    dnssec::NxProofKind,
    net::runtime::{Time, TokioRuntimeProvider},
    server::{Request, RequestHandler, ResponseHandler, ResponseInfo},
    store::in_memory::InMemoryZoneHandler,
    zone_handler::{AxfrPolicy, Catalog, ZoneType},
};
use parking_lot::RwLock;
use quantic_p2p::addrman::{ip_group, rand_u64};
use rustls_pki_types::PrivatePkcs8KeyDer;

/// TTL de los registros: corto, para que los resolvedores pidan otra selección pronto.
pub const TTL: u32 = 60;
/// Direcciones por respuesta (y por familia).
pub const MAX_ANSWERS: usize = 25;
/// Direcciones por grupo de red (/16 IPv4, /32 IPv6).
pub const MAX_PER_GROUP: usize = 2;
/// Vigencia de las firmas. Se refirma en cada refresco, mucho antes.
pub const SIG_DURATION: Duration = Duration::from_secs(7 * 86_400);

/// Elige al azar hasta [`MAX_ANSWERS`] direcciones con no más de [`MAX_PER_GROUP`] por grupo.
pub fn select_answers(good: &[IpAddr]) -> Vec<IpAddr> {
    let mut v = good.to_vec();
    for i in (1..v.len()).rev() {
        v.swap(i, (rand_u64() % (i as u64 + 1)) as usize);
    }
    let mut per_group: HashMap<Vec<u8>, usize> = HashMap::new();
    let mut out = Vec::new();
    for ip in v {
        if out.len() >= MAX_ANSWERS {
            break;
        }
        let c = per_group.entry(ip_group(ip)).or_default();
        if *c < MAX_PER_GROUP {
            *c += 1;
            out.push(ip);
        }
    }
    out
}

/// Llave de firma de la zona (Ed25519, algoritmo 15).
pub struct ZoneKey {
    pkcs8: Vec<u8>,
}

impl ZoneKey {
    /// Genera una nueva.
    pub fn generate() -> Result<Self, String> {
        let k = Ed25519SigningKey::generate_pkcs8().map_err(|e| e.to_string())?;
        Ok(Self {
            pkcs8: k.secret_pkcs8_der().to_vec(),
        })
    }

    /// Desde PKCS#8 DER (se valida).
    pub fn from_pkcs8(der: Vec<u8>) -> Result<Self, String> {
        let k = Self { pkcs8: der };
        k.signing_key()?;
        Ok(k)
    }

    /// PKCS#8 DER (para guardarla).
    pub fn pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    fn signing_key(&self) -> Result<Ed25519SigningKey, String> {
        Ed25519SigningKey::from_pkcs8(&PrivatePkcs8KeyDer::from(self.pkcs8.clone()))
            .map_err(|e| e.to_string())
    }

    /// DNSKEY pública (la que se publica y de la que sale el DS para la zona padre).
    pub fn dnskey(&self) -> Result<DNSKEY, String> {
        let pk = self
            .signing_key()?
            .to_public_key()
            .map_err(|e| e.to_string())?;
        Ok(DNSKEY::from_key(&pk))
    }

    /// Llave pública (para anclas de confianza en pruebas).
    pub fn public_key(&self) -> Result<hickory_proto::dnssec::PublicKeyBuf, String> {
        self.signing_key()?
            .to_public_key()
            .map_err(|e| e.to_string())
    }

    fn signer(&self, zone: &Name) -> Result<DnssecSigner, String> {
        let key = self.signing_key()?;
        let pk = key.to_public_key().map_err(|e| e.to_string())?;
        Ok(DnssecSigner::new(
            DNSKEY::from_key(&pk),
            Box::new(key),
            zone.clone(),
            SIG_DURATION,
        ))
    }
}

/// Datos fijos de la zona.
#[derive(Clone, Debug)]
pub struct ZoneInfo {
    /// Nombre de la zona (p. ej. `seed.quantic.example.`).
    pub origin: Name,
    /// Servidor de nombres autoritativo.
    pub ns: Name,
    /// Buzón del responsable (formato SOA).
    pub mbox: Name,
}

/// Construye y firma la zona con estas direcciones. Sin llave, la zona va sin firmar (solo
/// pruebas: el binario exige llave).
pub fn build_zone(
    info: &ZoneInfo,
    serial: u32,
    ips: &[IpAddr],
    key: Option<&ZoneKey>,
) -> Result<InMemoryZoneHandler<TokioRuntimeProvider>, String> {
    let mut z = InMemoryZoneHandler::<TokioRuntimeProvider>::empty(
        info.origin.clone(),
        ZoneType::Primary,
        AxfrPolicy::Deny,
        Some(NxProofKind::Nsec),
    );
    let o = &info.origin;
    let soa = SOA::new(
        info.ns.clone(),
        info.mbox.clone(),
        serial,
        600,
        300,
        86_400,
        TTL,
    );
    let mut put = |data: RData| -> Result<(), String> {
        if z.upsert_mut(Record::from_rdata(o.clone(), TTL, data), serial) {
            Ok(())
        } else {
            Err("registro rechazado por la zona".to_string())
        }
    };
    put(RData::SOA(soa))?;
    put(RData::NS(NS(info.ns.clone())))?;
    let v4: Vec<Ipv4Addr> = ips
        .iter()
        .filter_map(|i| match i {
            IpAddr::V4(v) => Some(*v),
            IpAddr::V6(_) => None,
        })
        .collect();
    let v6: Vec<Ipv6Addr> = ips
        .iter()
        .filter_map(|i| match i {
            IpAddr::V6(v) => Some(*v),
            IpAddr::V4(_) => None,
        })
        .collect();
    for v in v4.into_iter().take(MAX_ANSWERS) {
        put(RData::A(A(v)))?;
    }
    for v in v6.into_iter().take(MAX_ANSWERS) {
        put(RData::AAAA(AAAA(v)))?;
    }
    if let Some(k) = key {
        z.add_zone_signing_key_mut(k.signer(o)?)
            .map_err(|e| e.to_string())?;
        z.secure_zone_mut().map_err(|e| e.to_string())?;
    }
    Ok(z)
}

/// Atiende consultas con la última zona publicada. Las copias comparten la zona.
#[derive(Clone)]
pub struct SeedHandler {
    origin: Name,
    catalog: Arc<RwLock<Arc<Catalog>>>,
}

impl SeedHandler {
    /// Sin zona hasta el primer [`SeedHandler::publish`].
    pub fn new(origin: Name) -> Self {
        Self {
            origin,
            catalog: Arc::new(RwLock::new(Arc::new(Catalog::new()))),
        }
    }

    /// Reemplaza la zona servida.
    pub fn publish(&self, zone: InMemoryZoneHandler<TokioRuntimeProvider>) {
        let mut c = Catalog::new();
        c.upsert(self.origin.clone().into(), vec![Arc::new(zone)]);
        *self.catalog.write() = Arc::new(c);
    }
}

#[async_trait::async_trait]
impl RequestHandler for SeedHandler {
    async fn handle_request<R: ResponseHandler, T: Time>(
        &self,
        request: &Request,
        response_handle: R,
    ) -> ResponseInfo {
        let c = self.catalog.read().clone();
        c.handle_request::<R, T>(request, response_handle).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn como_mucho_dos_por_grupo_y_25_en_total() {
        // 300 direcciones en solo 3 /16.
        let crowded: Vec<IpAddr> = (0..300u32)
            .map(|i| IpAddr::from([8, (i % 3) as u8, (i / 3) as u8, 1]))
            .collect();
        let s = select_answers(&crowded);
        assert_eq!(s.len(), 3 * MAX_PER_GROUP);
        let mut g: HashMap<Vec<u8>, usize> = HashMap::new();
        for ip in &s {
            *g.entry(ip_group(*ip)).or_default() += 1;
        }
        assert!(g.values().all(|&n| n <= MAX_PER_GROUP));
        // Muchas redes distintas: se corta en 25.
        let spread: Vec<IpAddr> = (0..1000u32)
            .map(|i| IpAddr::from([20 + (i % 100) as u8, (i / 100) as u8, 0, 1]))
            .collect();
        assert_eq!(select_answers(&spread).len(), MAX_ANSWERS);
    }

    #[test]
    fn la_seleccion_varia() {
        let spread: Vec<IpAddr> = (0..1000u32)
            .map(|i| IpAddr::from([20 + (i % 100) as u8, (i / 100) as u8, 0, 1]))
            .collect();
        let a = select_answers(&spread);
        assert!((0..5).any(|_| select_answers(&spread) != a));
    }

    #[test]
    fn zona_firmada_se_construye() {
        let info = ZoneInfo {
            origin: Name::from_ascii("seed.prueba.").unwrap(),
            ns: Name::from_ascii("ns.prueba.").unwrap(),
            mbox: Name::from_ascii("admin.prueba.").unwrap(),
        };
        let k = ZoneKey::generate().unwrap();
        let k2 = ZoneKey::from_pkcs8(k.pkcs8().to_vec()).unwrap();
        assert_eq!(k.dnskey().unwrap(), k2.dnskey().unwrap());
        build_zone(&info, 1, &[IpAddr::from([8, 8, 8, 8])], Some(&k)).unwrap();
        assert!(ZoneKey::from_pkcs8(vec![1, 2, 3]).is_err());
    }
}
