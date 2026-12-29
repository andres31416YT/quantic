//! Qué falta para lanzar una red. Lo usan `quanticd --verificar-lanzamiento` (que solo lo
//! imprime) y el arranque de un binario de producción (que no arranca testnet ni mainnet si
//! falta algo).
use std::fmt;

use ruint::aliases::U256;

use super::CUSTODIOS_REQUERIDOS;
use crate::{
    genesis::{GenesisSpec, genesis_spec},
    params::{ChainParams, Network},
    validation::MAX_FUTURE_SECS_LAUNCH,
};

/// Semillas mínimas de una red: sin ellas un nodo nuevo no encuentra pares. Se exigen **las
/// dos** listas (las fijas son el respaldo si fallan las DNS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MinimosSemillas {
    /// Semillas DNS.
    pub dns: usize,
    /// Direcciones fijas.
    pub fijas: usize,
}

/// Mínimos de mainnet: 3 DNS y 6 fijas.
pub const MINIMOS_SEMILLAS_MAINNET: MinimosSemillas = MinimosSemillas { dns: 3, fijas: 6 };
/// Mínimos de testnet: 1 DNS y 3 fijas (ADR 0008: sus monedas no valen nada y la mina un
/// minero propio al principio).
pub const MINIMOS_SEMILLAS_TESTNET: MinimosSemillas = MinimosSemillas { dns: 1, fijas: 3 };

/// Mínimos de semillas de cada red, elegidos de forma explícita: sin caso por defecto, una red
/// nueva no compila hasta que se le den los suyos. Regtest no tiene (`None`): es local.
pub const fn minimos_semillas(network: Network) -> Option<MinimosSemillas> {
    match network {
        Network::Mainnet => Some(MINIMOS_SEMILLAS_MAINNET),
        Network::Testnet => Some(MINIMOS_SEMILLAS_TESTNET),
        Network::Regtest => None,
    }
}
/// Umbral de firmas de checkpoint (S4: 5 de 7).
pub const UMBRAL_CUSTODIOS: usize = 5;
/// Cuánto puede llevar el génesis en el pasado al verificar el lanzamiento: más que esto
/// significa que la red no arrancó a la hora del génesis (o que ya arrancó: ver
/// [`comprobacion_hora_genesis`]).
pub const MAX_ATRASO_ARRANQUE_SECS: u64 = 2 * 3600;

fn duracion(secs: u64) -> String {
    if secs >= 2 * 86_400 {
        format!("{} días", secs / 86_400)
    } else if secs >= 2 * 3600 {
        format!("{} h", secs / 3600)
    } else {
        format!("{} min", secs / 60)
    }
}

/// **La hora del génesis es la del arranque real** (`docs/dificultad-inicial.md`). ASERT mide
/// el atraso desde la hora del génesis: si la red empieza a minar después, cada 120 s de
/// diferencia es un bloque que regala. Se cumple si el génesis está en el futuro (nadie puede
/// minar el bloque 1 antes: su hora tiene que ser posterior a la del génesis y como mucho
/// [`MAX_FUTURE_SECS_LAUNCH`] por delante del reloj) o si pasaron como mucho
/// [`MAX_ATRASO_ARRANQUE_SECS`]. Depende del reloj: es para el momento del lanzamiento, no
/// para el arranque de cada nodo (`--ya-arrancada` la omite).
pub fn comprobacion_hora_genesis(spec: Option<&GenesisSpec>, now: u64) -> Comprobacion {
    let nombre = "hora del génesis = arranque real";
    let Some(g) = spec else {
        return Comprobacion {
            nombre,
            ok: false,
            detalle: "PENDIENTE(usuario): sin génesis no hay hora de arranque".into(),
        };
    };
    let (ok, detalle) = if g.time >= now {
        (
            true,
            format!(
                "{} (faltan {}): nadie puede minar el bloque 1 hasta {} min antes",
                g.time,
                duracion(g.time - now),
                MAX_FUTURE_SECS_LAUNCH / 60
            ),
        )
    } else if now - g.time <= MAX_ATRASO_ARRANQUE_SECS {
        (
            true,
            format!("{} (hace {})", g.time, duracion(now - g.time)),
        )
    } else {
        let atraso = now - g.time;
        (
            false,
            format!(
                "{} es de hace {}: si la red no mina desde esa hora, ASERT regalaría ~{} bloques. \
                 Rehacer el génesis con la hora real del arranque (ceremonia-genesis.md §3.3); \
                 si la red ya arrancó a esa hora, use --ya-arrancada",
                g.time,
                duracion(atraso),
                atraso / 120
            ),
        )
    };
    Comprobacion {
        nombre,
        ok,
        detalle,
    }
}

/// Una comprobación de lanzamiento.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comprobacion {
    /// Qué se comprueba.
    pub nombre: &'static str,
    /// Si se cumple.
    pub ok: bool,
    /// Valor encontrado o qué falta.
    pub detalle: String,
}

/// Algo que falta para lanzar (una comprobación que no se cumple).
pub type Pendiente = Comprobacion;

impl fmt::Display for Comprobacion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let marca = if self.ok { '✓' } else { '✗' };
        write!(f, "{marca} {}: {}", self.nombre, self.detalle)
    }
}

/// Todas las comprobaciones de lanzamiento de la red. Regtest no tiene ninguna: es local y
/// siempre se puede levantar.
pub fn comprobaciones_lanzamiento(p: &ChainParams) -> Vec<Comprobacion> {
    if p.network == Network::Regtest {
        return Vec::new();
    }
    let mut v = Vec::new();
    let mut c = |nombre, ok, detalle: String| {
        v.push(Comprobacion {
            nombre,
            ok,
            detalle,
        })
    };

    let spec = genesis_spec(p.network);
    c(
        "génesis definido",
        spec.is_some(),
        match spec {
            Some(g) => format!("id {}", g.id),
            None => "PENDIENTE(usuario): ceremonia de génesis (hora, mensaje e id)".into(),
        },
    );

    let n = p.checkpoint_signers.len();
    let distintas = p.checkpoint_signers.iter().enumerate().all(|(i, a)| {
        p.checkpoint_signers[i + 1..]
            .iter()
            .all(|b| a.mldsa_pk != b.mldsa_pk && a.slh_pk != b.slh_pk)
    });
    c(
        "custodios de checkpoints",
        n == CUSTODIOS_REQUERIDOS && distintas,
        if n == CUSTODIOS_REQUERIDOS && !distintas {
            "hay llaves repetidas entre custodios".into()
        } else if n == CUSTODIOS_REQUERIDOS {
            format!("{n}, todos con llaves distintas")
        } else {
            format!("{n} de {CUSTODIOS_REQUERIDOS}: PENDIENTE(usuario) (ceremonia, S4)")
        },
    );
    c(
        "umbral de checkpoints",
        p.checkpoint_threshold == UMBRAL_CUSTODIOS,
        format!(
            "{} de {CUSTODIOS_REQUERIDOS} (se exige {UMBRAL_CUSTODIOS})",
            p.checkpoint_threshold
        ),
    );

    let (dns, fijas) = (p.dns_seeds.len(), p.fixed_seeds.len());
    // Regtest ya salió arriba; si una red no tuviera mínimos, exigir los de mainnet (nunca
    // menos).
    let min = minimos_semillas(p.network).unwrap_or(MINIMOS_SEMILLAS_MAINNET);
    let semillas_ok = dns >= min.dns && fijas >= min.fijas;
    c(
        "semillas",
        semillas_ok,
        format!(
            "{dns} DNS y {fijas} fijas (se exigen ≥ {} y ≥ {}){}",
            min.dns,
            min.fijas,
            if semillas_ok {
                ""
            } else {
                ": PENDIENTE(usuario) (plan de infraestructura)"
            }
        ),
    );

    // Regla: 0 vale solo hasta la primera versión posterior al génesis (la del lanzamiento no
    // tiene cadena que fijar). Desde la siguiente, cada versión fija el trabajo de la cadena
    // real; esa comprobación es de la revisión de cada versión, no de este binario.
    c(
        "min_chainwork",
        true,
        if p.min_chainwork == U256::ZERO {
            "0: permitido solo hasta la primera versión posterior al génesis".into()
        } else {
            format!("{:#x}", p.min_chainwork)
        },
    );

    c(
        "dificultad inicial",
        p.asert_launch_height > 0 && p.asert_launch_half_life < p.asert_half_life,
        format!(
            "ancla {}, vida media de ASERT {} h hasta el bloque {} y {} h después",
            p.asert_anchor_bits
                .map_or("pow_limit".to_string(), |b| format!("{b:#010x}")),
            p.asert_launch_half_life / 3600,
            p.asert_launch_height,
            p.asert_half_life / 3600
        ),
    );

    let coin = match p.network {
        Network::Mainnet => 1_364_478_275,
        Network::Testnet | Network::Regtest => 1,
    };
    c(
        "tipo de moneda (SLIP-0044)",
        p.bip44_coin_type == coin,
        format!("{} (se exige {coin})", p.bip44_coin_type),
    );

    let ids: Vec<_> = Network::ALL
        .into_iter()
        .filter_map(|n| genesis_spec(n).map(|g| (n, g.id)))
        .collect();
    let repetido = ids.iter().enumerate().find_map(|(i, (a, ia))| {
        ids[i + 1..]
            .iter()
            .find(|(_, ib)| ia == ib)
            .map(|(b, _)| (*a, *b))
    });
    c(
        "ids de génesis distintos entre redes",
        repetido.is_none(),
        match repetido {
            Some((a, b)) => format!("{} y {} tienen el mismo génesis", a.name(), b.name()),
            None => format!("{} génesis definidos, todos distintos", ids.len()),
        },
    );
    v
}

/// Lo que falta para lanzar la red (vacío: lista para lanzar). Regtest siempre está lista.
pub fn pendientes_lanzamiento(p: &ChainParams) -> Vec<Pendiente> {
    comprobaciones_lanzamiento(p)
        .into_iter()
        .filter(|c| !c.ok)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::params::CheckpointSigner;

    fn signer(i: u8) -> CheckpointSigner {
        CheckpointSigner {
            mldsa_pk: vec![i; quantic_crypto::mldsa::PK_LEN],
            slh_pk: vec![i; super::super::SLH_PK_LEN],
        }
    }

    fn nombres(v: &[Pendiente]) -> Vec<&'static str> {
        v.iter().map(|c| c.nombre).collect()
    }

    /// La hora del génesis: futura o de hace ≤ 2 h, sí; más vieja, no (con cuántos bloques
    /// regalaría); sin génesis, pendiente. Datos de PRUEBA, no un génesis real.
    #[test]
    fn hora_del_genesis_es_la_del_arranque() {
        let g = |time| GenesisSpec {
            time,
            note: b"PRUEBA-NO-USAR",
            id: quantic_primitives::Hash48::ZERO,
        };
        let now = 1_900_000_000;
        let ok = |t| comprobacion_hora_genesis(Some(&g(t)), now).ok;
        assert!(ok(now + 7 * 86_400), "génesis futuro: nadie mina antes");
        assert!(ok(now));
        assert!(ok(now - MAX_ATRASO_ARRANQUE_SECS));
        assert!(!ok(now - MAX_ATRASO_ARRANQUE_SECS - 1));
        let c = comprobacion_hora_genesis(Some(&g(now - 30 * 86_400)), now);
        assert!(!c.ok);
        assert!(
            c.detalle.contains("30 días") && c.detalle.contains("~21600 bloques"),
            "{c}"
        );
        let c = comprobacion_hora_genesis(None, now);
        assert!(!c.ok && c.detalle.contains("PENDIENTE(usuario)"));
    }

    /// La dificultad inicial aparece en la lista y se cumple en las dos redes públicas.
    #[test]
    fn dificultad_inicial_en_la_lista() {
        for (p, ancla) in [
            (ChainParams::mainnet(), "0x1a0099b9"),
            (ChainParams::testnet(), "pow_limit"),
        ] {
            let c = comprobaciones_lanzamiento(&p)
                .into_iter()
                .find(|c| c.nombre == "dificultad inicial")
                .unwrap();
            assert!(c.ok);
            assert!(
                c.detalle.contains(ancla) && c.detalle.contains("1 h hasta el bloque 2160"),
                "{c}"
            );
        }
    }

    #[test]
    fn regtest_siempre_lista() {
        assert!(comprobaciones_lanzamiento(&ChainParams::regtest()).is_empty());
        assert!(pendientes_lanzamiento(&ChainParams::regtest()).is_empty());
    }

    /// Hoy (antes de la ceremonia) faltan génesis, custodios y semillas, y nada más.
    #[test]
    fn hoy_faltan_genesis_custodios_y_semillas() {
        for p in [ChainParams::mainnet(), ChainParams::testnet()] {
            let falta = pendientes_lanzamiento(&p);
            assert_eq!(
                nombres(&falta),
                ["génesis definido", "custodios de checkpoints", "semillas"],
                "{:?}",
                p.network
            );
            assert!(
                falta
                    .iter()
                    .all(|c| c.detalle.contains("PENDIENTE(usuario)"))
            );
            assert_eq!(comprobaciones_lanzamiento(&p).len(), 8);
        }
    }

    #[test]
    fn custodios_y_umbral() {
        let mut p = ChainParams::testnet();
        p.checkpoint_signers = (1..=7).map(signer).collect();
        assert!(!nombres(&pendientes_lanzamiento(&p)).contains(&"custodios de checkpoints"));
        p.checkpoint_signers[6] = signer(1);
        let f = pendientes_lanzamiento(&p);
        assert!(f.iter().any(|c| c.detalle.contains("repetidas")));
        p.checkpoint_signers = (1..=8).map(signer).collect();
        assert!(nombres(&pendientes_lanzamiento(&p)).contains(&"custodios de checkpoints"));
        p.checkpoint_signers = (1..=7).map(signer).collect();
        p.checkpoint_threshold = 4;
        assert!(nombres(&pendientes_lanzamiento(&p)).contains(&"umbral de checkpoints"));
    }

    /// Hacen falta las dos listas de semillas, no una u otra, con los mínimos de cada red.
    #[test]
    fn semillas_dns_y_fijas() {
        use std::net::SocketAddr;
        const A: SocketAddr = SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1)),
            19733,
        );
        const FIJAS: [SocketAddr; 6] = [A; 6];
        const DNS: [&str; 3] = ["a.invalid", "b.invalid", "c.invalid"];
        let falta = |p: &ChainParams| nombres(&pendientes_lanzamiento(p)).contains(&"semillas");

        // Mainnet: 3 DNS y 6 fijas, ni una menos.
        let mut m = ChainParams::mainnet();
        for (d, f, ok) in [
            (2, 6, false),
            (3, 5, false),
            (0, 6, false),
            (3, 0, false),
            (3, 6, true),
        ] {
            m.dns_seeds = &DNS[..d];
            m.fixed_seeds = &FIJAS[..f];
            assert_eq!(falta(&m), !ok, "mainnet {d} DNS y {f} fijas");
        }
        // Testnet: 1 DNS y 3 fijas.
        let mut t = ChainParams::testnet();
        for (d, f, ok) in [
            (1, 2, false),
            (0, 3, false),
            (0, 6, false),
            (1, 3, true),
            (3, 6, true),
        ] {
            t.dns_seeds = &DNS[..d];
            t.fixed_seeds = &FIJAS[..f];
            assert_eq!(falta(&t), !ok, "testnet {d} DNS y {f} fijas");
        }
    }

    /// Los mínimos se eligen por red. Los de mainnet no cambian (ADR 0008) y regtest no tiene.
    #[test]
    fn minimos_por_red() {
        assert_eq!(
            minimos_semillas(Network::Mainnet),
            Some(MinimosSemillas { dns: 3, fijas: 6 })
        );
        assert_eq!(
            minimos_semillas(Network::Testnet),
            Some(MinimosSemillas { dns: 1, fijas: 3 })
        );
        assert_eq!(minimos_semillas(Network::Regtest), None);
        let m = comprobaciones_lanzamiento(&ChainParams::mainnet());
        let s = m.iter().find(|c| c.nombre == "semillas").unwrap();
        assert!(s.detalle.contains("se exigen ≥ 3 y ≥ 6"), "{s}");
        let t = comprobaciones_lanzamiento(&ChainParams::testnet());
        let s = t.iter().find(|c| c.nombre == "semillas").unwrap();
        assert!(s.detalle.contains("se exigen ≥ 1 y ≥ 3"), "{s}");
    }

    #[test]
    fn tipo_de_moneda() {
        let mut p = ChainParams::mainnet();
        p.bip44_coin_type = 1;
        assert!(nombres(&pendientes_lanzamiento(&p)).contains(&"tipo de moneda (SLIP-0044)"));
        let mut t = ChainParams::testnet();
        t.bip44_coin_type = 1_364_478_275;
        assert!(nombres(&pendientes_lanzamiento(&t)).contains(&"tipo de moneda (SLIP-0044)"));
    }

    #[test]
    fn linea_con_marca() {
        let c = Comprobacion {
            nombre: "x",
            ok: true,
            detalle: "y".into(),
        };
        assert_eq!(c.to_string(), "✓ x: y");
        let c = Comprobacion { ok: false, ..c };
        assert_eq!(c.to_string(), "✗ x: y");
    }
}
