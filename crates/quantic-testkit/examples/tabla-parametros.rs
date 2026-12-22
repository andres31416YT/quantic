//! Escribe en la salida estándar `docs/parametros-lanzamiento.md`: una tabla por red con cada
//! parámetro, de dónde sale y si está fijo o pendiente. Los valores se leen del código, así que la
//! tabla nunca miente: el CI (trabajo `vectors`) la regenera y falla si difiere del archivo.
//!
//! Uso: `cargo run -p quantic-testkit --example tabla-parametros > docs/parametros-lanzamiento.md`
#![allow(missing_docs)]

use std::fmt::Write as _;

use quantic_consensus::{
    ChainParams, Network, emission, fees, genesis, lanzamiento,
    validation::{MAX_FUTURE_SECS, MAX_FUTURE_SECS_LAUNCH},
};
use quantic_primitives::Amount;
use quantic_wallet::policy::ConfirmationPolicy;

const PENDIENTE: &str = "`PENDIENTE(usuario)`";
const FIJO: &str = "fijo";

fn qtic(q: u64) -> String {
    let ent = q / Amount::COIN;
    let frac = q % Amount::COIN;
    if frac == 0 {
        format!("{ent} QTIC")
    } else {
        let f = format!("{frac:08}");
        format!("{ent},{} QTIC", f.trim_end_matches('0'))
    }
}

fn magic(m: [u8; 4]) -> String {
    let txt: String = m[..3].iter().map(|&b| b as char).collect();
    format!("`{txt}\\x{:02x}`", m[3])
}

fn red(out: &mut String, p: &ChainParams) {
    let n = p.network;
    let fila = |out: &mut String, param: &str, valor: String, origen: &str, estado: &str| {
        let _ = writeln!(out, "| {param} | {valor} | {origen} | {estado} |");
    };
    let _ = writeln!(out, "## {}\n", n.name());
    let _ = writeln!(out, "| Parámetro | Valor | Origen | Estado |");
    let _ = writeln!(out, "|---|---|---|---|");
    fila(out, "Bytes mágicos", magic(p.magic), "especificación", FIJO);
    fila(out, "Puerto P2P", p.default_port.to_string(), "S2", FIJO);
    fila(
        out,
        "Puerto RPC (solo 127.0.0.1)",
        p.rpc_port.to_string(),
        "P2P + 1",
        FIJO,
    );
    fila(
        out,
        "HRP Bech32m",
        format!("`{}`", p.hrp),
        "S2, SLIP-0173",
        FIJO,
    );
    fila(
        out,
        "Tipo de moneda (cartera)",
        p.bip44_coin_type.to_string(),
        "SLIP-0044, ADR-0007",
        FIJO,
    );
    fila(
        out,
        "Intervalo entre bloques",
        format!("{} s", p.target_spacing),
        "especificación",
        FIJO,
    );
    fila(
        out,
        "Vida media de ASERT",
        format!("{} s ({} h)", p.asert_half_life, p.asert_half_life / 3600),
        "S7, ADR-0006",
        FIJO,
    );
    fila(
        out,
        "Fase de arranque de ASERT",
        if p.asert_launch_height == 0 {
            "no".into()
        } else {
            format!(
                "vida media {} s ({} h) hasta el bloque {}",
                p.asert_launch_half_life,
                p.asert_launch_half_life / 3600,
                p.asert_launch_height
            )
        },
        "dificultad-inicial.md (16-dic-2026)",
        FIJO,
    );
    fila(
        out,
        "Ancla de ASERT",
        match p.asert_anchor_bits {
            Some(b) => format!("`0x{b:08x}`"),
            None => "los `bits` del génesis".into(),
        },
        "dificultad-inicial.md (16-dic-2026)",
        FIJO,
    );
    fila(
        out,
        "`pow_limit_bits`",
        format!("`0x{:08x}`", p.pow_limit_bits),
        "especificación",
        FIJO,
    );
    fila(
        out,
        "Sin ajuste de dificultad",
        if p.pow_no_retarget { "sí" } else { "no" }.into(),
        "solo regtest",
        FIJO,
    );
    fila(
        out,
        "Bloque adaptativo",
        format!(
            "{}–{} MB, mediana de {} bloques",
            p.min_block_bytes / 1_000_000,
            p.max_block_bytes / 1_000_000,
            p.block_median_window
        ),
        "especificación",
        FIJO,
    );
    fila(
        out,
        "`min_chainwork`",
        p.min_chainwork.to_string(),
        "0 hasta el génesis",
        FIJO,
    );
    fila(
        out,
        "Reorganización máxima",
        format!("{} bloques", p.max_reorg_depth),
        "especificación",
        FIJO,
    );
    fila(
        out,
        "Madurez de la coinbase",
        format!("{} bloques", p.coinbase_maturity),
        "especificación",
        FIJO,
    );
    fila(
        out,
        "Espera del commit",
        format!("{} bloques", p.reveal_delay),
        "S8",
        FIJO,
    );
    fila(
        out,
        "Hoja de recuperación",
        format!("{:?}", p.recovery_params),
        "S6",
        FIJO,
    );
    fila(
        out,
        "Etiqueta AuxPoW",
        format!("`{}`", String::from_utf8_lossy(p.auxpow_tag)),
        "S3",
        FIJO,
    );
    fila(
        out,
        "Varias salientes por /16",
        if p.allow_same_netgroup {
            "sí"
        } else {
            "no (máx. 2)"
        }
        .into(),
        "solo regtest",
        FIJO,
    );
    let (custodios, sha, dns, fijas) = match n {
        Network::Mainnet => (
            lanzamiento::mainnet::CUSTODIOS.len(),
            lanzamiento::mainnet::CUSTODIOS_SHA3_384,
            p.dns_seeds.len(),
            p.fixed_seeds.len(),
        ),
        Network::Testnet => (
            lanzamiento::testnet::CUSTODIOS.len(),
            lanzamiento::testnet::CUSTODIOS_SHA3_384,
            p.dns_seeds.len(),
            p.fixed_seeds.len(),
        ),
        Network::Regtest => (0, "", 0, 0),
    };
    if n == Network::Regtest {
        fila(
            out,
            "Custodios de checkpoints",
            "ninguno (umbral 0)".into(),
            "regtest",
            FIJO,
        );
        fila(out, "Semillas", "ninguna".into(), "regtest", FIJO);
    } else {
        fila(
            out,
            "Umbral de checkpoints",
            format!(
                "{} de {}, cada {} bloques, validez {} bloques",
                p.checkpoint_threshold,
                lanzamiento::CUSTODIOS_REQUERIDOS,
                p.checkpoint_interval,
                p.checkpoint_validity
            ),
            "S4, `checkpoints.md`",
            FIJO,
        );
        let listo = custodios == lanzamiento::CUSTODIOS_REQUERIDOS;
        fila(
            out,
            "Custodios de checkpoints",
            if listo {
                format!("{custodios}, SHA3-384 `{sha}`")
            } else {
                format!("{custodios} de {}", lanzamiento::CUSTODIOS_REQUERIDOS)
            },
            "S4, ceremonia §3.3",
            if listo { FIJO } else { PENDIENTE },
        );
        // Los mínimos de cada red, tal como los exige `--verificar-lanzamiento`.
        let min = lanzamiento::minimos_semillas(n).unwrap_or(lanzamiento::MINIMOS_SEMILLAS_MAINNET);
        let listas = dns >= min.dns && fijas >= min.fijas;
        fila(
            out,
            "Semillas",
            format!(
                "{dns} DNS, {fijas} fijas (mín. {} y {})",
                min.dns, min.fijas
            ),
            "plan de infraestructura",
            if listas { FIJO } else { PENDIENTE },
        );
    }
    match genesis::genesis_spec(n) {
        Some(g) => {
            let origen = if n == Network::Regtest {
                "red local, sin ceremonia"
            } else {
                "ceremonia §3.3"
            };
            fila(out, "Hora del génesis", g.time.to_string(), origen, FIJO);
            fila(
                out,
                "Mensaje del génesis",
                format!("`{}`", String::from_utf8_lossy(g.note)),
                origen,
                FIJO,
            );
            fila(
                out,
                "Id del génesis",
                format!("`{}`", g.id),
                "calculado",
                FIJO,
            );
        }
        None => {
            fila(
                out,
                "Hora del génesis",
                "—".into(),
                "ceremonia §3.3",
                PENDIENTE,
            );
            fila(
                out,
                "Mensaje del génesis",
                "—".into(),
                "ceremonia §3.3",
                PENDIENTE,
            );
            fila(
                out,
                "Id del génesis",
                "—".into(),
                "calculado en la ceremonia",
                PENDIENTE,
            );
        }
    }
    let _ = writeln!(out);
}

fn main() {
    let mut out = String::new();
    out.push_str(
        "# Parámetros de lanzamiento\n\n\
         <!-- Generado por `cargo run -p quantic-testkit --example tabla-parametros`. \
         NO EDITAR A MANO: el CI lo regenera y falla si difiere. -->\n\n\
         Valores leídos del código. Origen: S1–S13 (fijados el 5-dic-2026) y \
         \"especificación\" en [`especificacion-repositorio.md`](especificacion-repositorio.md), \
         ADR en [`adr/`](adr/). `fijo`: decidido; \
         cambiarlo obliga a cambiar la prueba `parametros_congelados`. `PENDIENTE(usuario)`: \
         lo fija el responsable del proyecto en la ceremonia de génesis o en el plan de \
         infraestructura ([`ceremonia-genesis.md`](ceremonia-genesis.md), \
         [`spec/lanzamiento/`](../spec/lanzamiento/README.md)). \
         `quanticd --verificar-lanzamiento --network <red>` lista lo que falta.\n\n",
    );
    for n in [Network::Mainnet, Network::Testnet, Network::Regtest] {
        red(&mut out, &ChainParams::for_network(n));
    }
    let c = ConfirmationPolicy::default();
    out.push_str("## Comunes a las tres redes\n\n");
    out.push_str("| Parámetro | Valor | Origen | Estado |\n|---|---|---|---|\n");
    let filas = [
        ("Subsidio inicial", qtic(emission::INITIAL_SUBSIDY), "S1"),
        (
            "Reducción a la mitad",
            format!("cada {} bloques (4 años)", emission::HALVING_INTERVAL),
            "S1",
        ),
        ("Emisión de cola", qtic(emission::TAIL_SUBSIDY), "S1"),
        (
            "`MAX_MONEY` (tope por transacción)",
            qtic(Amount::MAX_MONEY.0),
            "S1",
        ),
        (
            "Objetivo de la tarifa base",
            "límite duro / 2, en bytes".into(),
            "S9",
        ),
        (
            "Tarifa base mínima",
            format!("{} quanta/vbyte", fees::MIN_BASE_FEE),
            "S10",
        ),
        (
            "Adelanto máximo del reloj",
            format!("{} s", MAX_FUTURE_SECS),
            "S11",
        ),
        (
            "Adelanto máximo en la fase de arranque",
            format!(
                "{} s (bloques 1 a `asert_launch_height`)",
                MAX_FUTURE_SECS_LAUNCH
            ),
            "dificultad-inicial.md (16-dic-2026)",
        ),
        (
            "Reemplazo por tarifa",
            "full-RBF y CPFP (política)".into(),
            "S12",
        ),
        (
            "Propina mínima de retransmisión",
            format!("{} quanta/vbyte", quantic_mempool::MIN_RELAY_TIP),
            "S12",
        ),
        (
            "Confirmaciones exigidas",
            format!(
                "{} / {} / {} (desde {} y {})",
                c.required(0),
                c.required(c.medium_from),
                c.required(c.large_from),
                qtic(c.medium_from),
                qtic(c.large_from)
            ),
            "S13",
        ),
    ];
    for (p, v, o) in filas {
        let _ = writeln!(out, "| {p} | {v} | {o} | {FIJO} |");
    }
    print!("{out}");
}
