//! Dificultad inicial (`docs/dificultad-inicial.md`): simula el lanzamiento con 1 PH/s, 1 EH/s
//! y 1000 EH/s de minería fusionada desde el bloque 1, con la misma función de consenso que valida
//! los bloques (`pow::next_bits`). Cada bloque tarda su tiempo esperado (trabajo / hashrate).
//!
//! "Regalados": bloques minados por encima del calendario (altura − tiempo / 120 s) cuando la
//! dificultad llega a ±2 % del equilibrio.
#![allow(clippy::unwrap_used, missing_docs)]

use quantic_consensus::{
    ChainParams,
    pow::{AsertAnchor, block_work, next_bits, target_from_bits},
};
use ruint::aliases::U256;

const PH: f64 = 1e15;
const EH: f64 = 1e18;
const G: u64 = 1_900_000_000;

fn f64_de(x: U256) -> f64 {
    x.as_limbs()
        .iter()
        .enumerate()
        .map(|(i, l)| (*l as f64) * 2f64.powi(64 * i as i32))
        .sum()
}

struct Resultado {
    regalados: f64,
    altura_equilibrio: u64,
    horas: f64,
}

/// `tiempo(h)`: segundos que tarda el bloque `h` dado su trabajo esperado en hashes.
fn simular(
    p: &ChainParams,
    hashrate: f64,
    mut ruido: impl FnMut() -> f64,
) -> Vec<(u64, U256, f64)> {
    let mut a = AsertAnchor::new(G, p.pow_limit_bits);
    let mut t = 0.0f64;
    let mut parent_time = G;
    let mut out = Vec::new();
    for h in 1..=(p.asert_launch_height + 600).max(40_000) {
        let bits = next_bits(p, &a, h - 1, parent_time).unwrap();
        let target = target_from_bits(bits).unwrap();
        t += f64_de(block_work(target)) / hashrate * ruido();
        let time = G + t as u64;
        a.observe(p, h, time, bits);
        parent_time = time;
        out.push((h, target, t));
    }
    out
}

fn regalados(p: &ChainParams, hashrate: f64) -> Resultado {
    let eq = 2f64.powi(256) / (hashrate * p.target_spacing as f64);
    for (h, target, t) in simular(p, hashrate, || 1.0) {
        if h > 1 && (f64_de(target) / eq - 1.0).abs() < 0.02 {
            return Resultado {
                regalados: h as f64 - t / p.target_spacing as f64,
                altura_equilibrio: h,
                horas: t / 3600.0,
            };
        }
    }
    panic!("no llegó al equilibrio");
}

/// La misma red sin la fase de arranque ni ancla (como antes de la decisión).
fn como_antes(p: &ChainParams) -> ChainParams {
    let mut q = p.clone();
    q.asert_launch_height = 0;
    q.asert_anchor_bits = None;
    q
}

#[test]
fn regalados_al_lanzar() {
    // (red, hashrate, tope de regalados ahora, regalados antes aproximados)
    let casos = [
        ("mainnet", ChainParams::mainnet(), PH, 1.0, 8_895.0),
        ("mainnet", ChainParams::mainnet(), EH, 310.0, 12_482.0),
        (
            "mainnet",
            ChainParams::mainnet(),
            1000.0 * EH,
            610.0,
            16_070.0,
        ),
        ("testnet", ChainParams::testnet(), PH, 760.0, 8_895.0),
        ("testnet", ChainParams::testnet(), EH, 1_060.0, 12_482.0),
        (
            "testnet",
            ChainParams::testnet(),
            1000.0 * EH,
            1_360.0,
            16_070.0,
        ),
    ];
    for (red, p, hr, tope, antes) in casos {
        let r = regalados(&p, hr);
        let v = regalados(&como_antes(&p), hr);
        eprintln!(
            "{red} {:>9.0} PH/s: {:>6.0} regalados ({:>6.0} QTIC), equilibrio en el bloque {:>4} \
             ({:.1} h); sin la decisión: {:>6.0}",
            hr / PH,
            r.regalados,
            r.regalados * 6.0,
            r.altura_equilibrio,
            r.horas,
            v.regalados
        );
        assert!(r.regalados <= tope, "{red} {hr}: {}", r.regalados);
        assert!(
            (v.regalados - antes).abs() < 50.0,
            "{red} {hr}: antes {}",
            v.regalados
        );
        // El equilibrio llega dentro de la fase de arranque, con margen.
        assert!(
            r.altura_equilibrio * 10 < p.asert_launch_height * 8,
            "{red} {hr}: equilibrio en {}",
            r.altura_equilibrio
        );
    }
}

/// Si el ancla de mainnet resulta alta (llegan 100 TH/s), la red no se traba: el bloque 1
/// tarda ~20 min y en menos de un día la dificultad se equilibra.
#[test]
fn mainnet_con_menos_hashrate_que_el_ancla() {
    let p = ChainParams::mainnet();
    let sim = simular(&p, 0.1 * PH, || 1.0);
    assert!(
        (1_150.0..1_250.0).contains(&sim[0].2),
        "bloque 1 en {} s",
        sim[0].2
    );
    let r = regalados(&p, 0.1 * PH);
    assert!(r.horas < 24.0, "{} h", r.horas);
    assert!(
        r.regalados <= 0.0,
        "una red lenta no regala: {}",
        r.regalados
    );
}

/// Con tiempos de bloque aleatorios (exponenciales), el salto de dificultad entre bloques en
/// la transición no es mayor que los de la fase de arranque.
#[test]
fn transicion_sin_saltos_bruscos() {
    let p = ChainParams::mainnet();
    let h = p.asert_launch_height;
    let mut estado: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut exp = move || {
        // xorshift64*: determinista, sin dependencias.
        estado ^= estado >> 12;
        estado ^= estado << 25;
        estado ^= estado >> 27;
        let u = (estado.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64;
        -(1.0 - u).ln()
    };
    let (mut transicion, mut fase1) = (0.0f64, 0.0f64);
    for _ in 0..20 {
        let sim = simular(&p, PH, &mut exp);
        for w in sim.windows(2) {
            let (h1, t0, t1) = (w[1].0, f64_de(w[0].1), f64_de(w[1].1));
            let salto = (t1 / t0).log2().abs();
            if (h..=h + 2).contains(&h1) {
                transicion = transicion.max(salto);
            } else if (h - 200..h).contains(&h1) {
                fase1 = fase1.max(salto);
            }
        }
    }
    eprintln!("salto máximo: transición {transicion:.4}, fase de arranque {fase1:.4}");
    assert!(transicion <= fase1, "{transicion} > {fase1}");
}

/// Bajada de dificultad del bloque siguiente cuando un bloque se adelanta `l` segundos (lo
/// máximo que deja `max_future_secs`), medida con `next_bits`. Los primeros 400 bloques van a
/// 1 s para que la dificultad quede por encima de `pow_limit` (de ahí no puede bajar).
fn bajada_por_adelanto(p: &ChainParams, altura: u64, l: u64) -> f64 {
    let mut a = AsertAnchor::new(G, p.pow_limit_bits);
    let mut t = G;
    for h in 1..altura {
        let bits = next_bits(p, &a, h - 1, t).unwrap();
        t += if h <= 400 { 1 } else { p.target_spacing };
        a.observe(p, h, t, bits);
    }
    let honesto = f64_de(target_from_bits(next_bits(p, &a, altura - 1, t).unwrap()).unwrap());
    let adelantado =
        f64_de(target_from_bits(next_bits(p, &a, altura - 1, t + l).unwrap()).unwrap());
    1.0 - honesto / adelantado
}

/// 120 s es el único de los evaluados (120, 180, 300) que deja la bajada por bloque adelantado
/// en ≤ 3 % durante la fase de arranque. Después de la transición, 600 s dan < 1 %.
#[test]
fn margen_de_hora_futura_en_el_arranque() {
    use quantic_consensus::validation::{MAX_FUTURE_SECS, max_future_secs};
    for p in [ChainParams::mainnet(), ChainParams::testnet()] {
        let h = p.asert_launch_height;
        for (l, bajada) in [(120, 0.023), (180, 0.034), (300, 0.056), (600, 0.109)] {
            let b = bajada_por_adelanto(&p, 500, l);
            eprintln!("{:?} {l:>3} s: bajada {:.2} %", p.network, b * 100.0);
            assert!((b - bajada).abs() < 0.001, "{l}: {b}");
        }
        let l = max_future_secs(&p, h);
        assert!(bajada_por_adelanto(&p, h, l) <= 0.03, "fase de arranque");
        assert!(bajada_por_adelanto(&p, 500, 180) > 0.03, "180 s no cumple");
        assert_eq!(max_future_secs(&p, h + 1), MAX_FUTURE_SECS);
        let despues = bajada_por_adelanto(&p, h + 100, MAX_FUTURE_SECS);
        eprintln!(
            "{:?} 600 s tras la transición: {:.2} %",
            p.network,
            despues * 100.0
        );
        assert!(despues < 0.01);
    }
}
