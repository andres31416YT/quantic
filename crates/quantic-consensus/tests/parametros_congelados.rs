//! Parámetros congelados: cada valor de consenso y de red de las tres redes (S1–S13, fijados el
//! 5-dic-2026), escrito a mano. Si esta prueba falla, alguien cambió un parámetro: hay que
//! decidirlo a propósito y cambiar aquí el valor, en el mismo PR, con su justificación. Lo que
//! vive fuera de `quantic-consensus` (S12 mempool, S13 cartera) se congela en
//! `quantic-testkit/tests/parametros_congelados.rs`.
#![allow(clippy::unwrap_used)]

use quantic_consensus::{
    ChainParams, Network, emission, fees, genesis, lanzamiento,
    validation::{MAX_FUTURE_SECS, MAX_FUTURE_SECS_LAUNCH, max_future_secs},
};
use quantic_crypto::slhdsa;
use quantic_primitives::Amount;
use ruint::aliases::U256;

/// Lo que comparten las tres redes.
fn comunes(p: &ChainParams) {
    let n = p.network;
    assert_eq!(p.target_spacing, 120, "{n:?}: espaciado");
    assert_eq!(p.asert_half_life, 43_200, "{n:?}: S7 vida media de ASERT");
    // Si se agrega un campo a `ChainParams`, esto deja de compilar: hay que congelarlo aquí.
    let ChainParams {
        network: _,
        magic: _,
        default_port: _,
        rpc_port: _,
        hrp: _,
        target_spacing: _,
        asert_half_life: _,
        asert_launch_half_life: _,
        asert_launch_height: _,
        asert_anchor_bits: _,
        pow_limit_bits: _,
        pow_no_retarget: _,
        min_block_bytes: _,
        max_block_bytes: _,
        block_median_window: _,
        min_chainwork: _,
        max_reorg_depth: _,
        coinbase_maturity: _,
        allow_same_netgroup: _,
        dns_seeds: _,
        fixed_seeds: _,
        auxpow_tag: _,
        checkpoint_signers: _,
        checkpoint_threshold: _,
        checkpoint_interval: _,
        checkpoint_validity: _,
        reveal_delay: _,
        emergency_from_height: _,
        recovery_params: _,
        bip44_coin_type: _,
    } = p;
    assert_eq!(p.min_block_bytes, 4_000_000, "{n:?}: bloque mínimo");
    assert_eq!(p.max_block_bytes, 8_000_000, "{n:?}: bloque máximo");
    assert_eq!(p.block_median_window, 720, "{n:?}: ventana de la mediana");
    assert_eq!(p.min_chainwork, U256::ZERO, "{n:?}: 0 hasta el génesis");
    assert_eq!(p.max_reorg_depth, 20, "{n:?}: reorganización máxima");
    assert_eq!(p.coinbase_maturity, 100, "{n:?}: madurez de la coinbase");
    assert_eq!(p.checkpoint_interval, 30, "{n:?}: intervalo de checkpoints");
    assert_eq!(
        p.checkpoint_validity, 262_800,
        "{n:?}: validez de checkpoints"
    );
    assert_eq!(p.reveal_delay, 21, "{n:?}: S8 espera del commit");
    assert_eq!(p.emergency_from_height, None, "{n:?}: válvula sin activar");
    assert_eq!(
        p.recovery_params,
        slhdsa::Params::Sha2_256s,
        "{n:?}: S6 hoja de recuperación"
    );
    assert_eq!(p.auxpow_tag, b"QNTCBLK:", "{n:?}: S3 etiqueta AuxPoW");
}

#[test]
fn mainnet() {
    let p = ChainParams::mainnet();
    comunes(&p);
    assert_eq!(p.network, Network::Mainnet);
    assert_eq!(p.magic, *b"QTI\x01");
    assert_eq!((p.default_port, p.rpc_port), (9733, 9734));
    assert_eq!(p.hrp, "qt");
    assert_eq!(p.bip44_coin_type, 1_364_478_275);
    assert_eq!(p.pow_limit_bits, 0x1d00_ffff);
    // Dificultad inicial (16-dic-2026): ancla de 1 PH/s y 1 h de vida media en 2 160 bloques.
    assert_eq!(p.asert_anchor_bits, Some(0x1a00_99b9));
    assert_eq!(
        (p.asert_launch_half_life, p.asert_launch_height),
        (3_600, 2_160)
    );
    assert!(!p.pow_no_retarget);
    assert!(!p.allow_same_netgroup);
    assert_eq!(p.checkpoint_threshold, 5);
    assert_eq!(p.dns_seeds, lanzamiento::mainnet::DNS_SEEDS);
    assert_eq!(p.fixed_seeds, lanzamiento::mainnet::FIXED_SEEDS);
    assert_eq!(
        p.checkpoint_signers.len(),
        lanzamiento::mainnet::CUSTODIOS.len()
    );
}

#[test]
fn testnet() {
    let p = ChainParams::testnet();
    comunes(&p);
    assert_eq!(p.network, Network::Testnet);
    assert_eq!(p.magic, *b"QTI\x02");
    assert_eq!((p.default_port, p.rpc_port), (19733, 19734));
    assert_eq!(p.hrp, "tqt");
    assert_eq!(p.bip44_coin_type, 1);
    assert_eq!(p.pow_limit_bits, 0x1d00_ffff);
    // Sin ancla (arranca en pow_limit); misma fase de arranque que mainnet.
    assert_eq!(p.asert_anchor_bits, None);
    assert_eq!(
        (p.asert_launch_half_life, p.asert_launch_height),
        (3_600, 2_160)
    );
    assert!(!p.pow_no_retarget);
    assert!(!p.allow_same_netgroup);
    assert_eq!(p.checkpoint_threshold, 5);
    assert_eq!(p.dns_seeds, lanzamiento::testnet::DNS_SEEDS);
    assert_eq!(p.fixed_seeds, lanzamiento::testnet::FIXED_SEEDS);
    assert_eq!(
        p.checkpoint_signers.len(),
        lanzamiento::testnet::CUSTODIOS.len()
    );
}

#[test]
fn regtest() {
    let p = ChainParams::regtest();
    comunes(&p);
    assert_eq!(p.network, Network::Regtest);
    assert_eq!(p.magic, *b"QTI\x03");
    assert_eq!((p.default_port, p.rpc_port), (29733, 29734));
    assert_eq!(p.hrp, "rqt");
    assert_eq!(p.bip44_coin_type, 1);
    assert_eq!(p.pow_limit_bits, 0x207f_ffff);
    assert!(p.pow_no_retarget);
    // Sin ajuste de dificultad: ni ancla ni fase de arranque.
    assert_eq!((p.asert_anchor_bits, p.asert_launch_height), (None, 0));
    assert!(p.allow_same_netgroup);
    assert_eq!(p.checkpoint_threshold, 0);
    assert!(p.dns_seeds.is_empty() && p.fixed_seeds.is_empty());
    assert!(p.checkpoint_signers.is_empty());
    assert_eq!(
        genesis::genesis_spec(Network::Regtest).map(|g| (g.time, g.note)),
        Some((genesis::REGTEST_GENESIS_TIME, &b"Quantic regtest"[..]))
    );
}

/// S1 (emisión), S9 y S10 (tarifa base) y S11 (reloj).
#[test]
fn constantes_de_consenso() {
    assert_eq!(emission::INITIAL_SUBSIDY, 6 * Amount::COIN, "S1");
    assert_eq!(emission::HALVING_INTERVAL, 1_051_200, "S1: 4 años");
    assert_eq!(emission::TAIL_SUBSIDY, 30_000_000, "S1: cola 0,3 QTIC");
    assert_eq!(emission::subsidy(0), 600_000_000);
    assert_eq!(Amount::MAX_MONEY, Amount(30_000_000 * 100_000_000), "S1");
    assert_eq!(
        fees::base_fee_target(8_000_000),
        4_000_000,
        "S9: límite / 2"
    );
    assert_eq!(fees::MIN_BASE_FEE, 1, "S10");
    assert_eq!(MAX_FUTURE_SECS, 600, "S11: 10 min");
    // Fase de arranque de ASERT (16-dic-2026): 2 min hasta el bloque 2 160; 10 min desde el 2 161.
    assert_eq!(MAX_FUTURE_SECS_LAUNCH, 120);
    for p in [ChainParams::mainnet(), ChainParams::testnet()] {
        let n = p.network;
        assert_eq!(max_future_secs(&p, 1), 120, "{n:?}");
        assert_eq!(max_future_secs(&p, 2_160), 120, "{n:?}");
        assert_eq!(max_future_secs(&p, 2_161), 600, "{n:?}");
    }
    assert_eq!(max_future_secs(&ChainParams::regtest(), 1), 600);
}
