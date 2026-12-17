//! Máximo adelanto de la hora de un bloque (`docs/dificultad-inicial.md`): 120 s en la fase de
//! arranque de ASERT (bloques 1 a `asert_launch_height`) y 600 s después. La validación de la
//! cadena (`check_header`), la presincronización de encabezados y `submitauxblock` (minería
//! fusionada) tienen que coincidir justo en el límite, a los dos lados de la transición.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use quantic_chainstate::{Chain, ChainError};
use quantic_consensus::{
    BlockError, ChainParams,
    validation::{MAX_FUTURE_SECS, MAX_FUTURE_SECS_LAUNCH, max_future_secs},
};
use quantic_mempool::Mempool;
use quantic_node::{
    auxblock::AuxTemplates,
    presync::{Presync, Step},
};
use quantic_p2p::message::HeaderEntry;
use quantic_primitives::Hash48;
use quantic_storage::MemoryStore;
use quantic_testkit::merge_mine;
use ruint::aliases::U256;

const H: u64 = 4;
const G: u64 = quantic_consensus::genesis::REGTEST_GENESIS_TIME;

/// Regtest (dificultad mínima, para minar en CPU) con una fase de arranque de `H` bloques. El
/// trabajo mínimo alto obliga a pasar por la presincronización.
fn params() -> ChainParams {
    let mut p = ChainParams::regtest();
    p.asert_launch_height = H;
    p.min_chainwork = U256::MAX >> 1;
    p
}

fn chain() -> Chain {
    Chain::open(Arc::new(MemoryStore::default()), params()).unwrap()
}

/// ¿Acepta la cadena el encabezado? `Err` solo puede ser por hora futura.
fn cadena(c: &mut Chain, b: &quantic_primitives::Block, now: u64) -> bool {
    match c.accept_header(&b.header, None, now) {
        Ok(_) => true,
        Err(ChainError::Invalid(BlockError::TimeTooNew)) => false,
        Err(e) => panic!("{e}"),
    }
}

/// ¿Lo deja pasar la presincronización?
fn presync(c: &Chain, b: &quantic_primitives::Block, now: u64) -> bool {
    let tip = c.tip().unwrap().id;
    let mut ps = Presync::new(c, &tip, now).unwrap();
    let e = HeaderEntry {
        header: b.header.clone(),
        aux_pow: None,
    };
    match ps.process(c, &[e], now) {
        Step::More(_) | Step::LowWork => true,
        Step::Future => false,
        other => panic!("{other:?}"),
    }
}

#[test]
fn limite_por_altura() {
    let p = params();
    for h in 1..=H {
        assert_eq!(max_future_secs(&p, h), MAX_FUTURE_SECS_LAUNCH, "{h}");
    }
    assert_eq!(max_future_secs(&p, H + 1), MAX_FUTURE_SECS);
    for p in [ChainParams::mainnet(), ChainParams::testnet()] {
        assert_eq!(max_future_secs(&p, 1), 120);
        assert_eq!(max_future_secs(&p, 2_160), 120);
        assert_eq!(max_future_secs(&p, 2_161), 600);
    }
    // Regtest no tiene fase de arranque.
    assert_eq!(max_future_secs(&ChainParams::regtest(), 1), 600);
}

/// En cada altura de 1 a H + 3, un bloque adelantado L − 1, L y L + 1 segundos (L el límite de
/// esa altura): la cadena y la presincronización dicen lo mismo, y aceptan justo hasta L.
#[test]
fn validacion_y_presync_coinciden_en_el_limite() {
    let mut c = chain();
    let now = G + 1_000_000;
    for h in 1..=H + 3 {
        let l = max_future_secs(&params(), h);
        for adelanto in [l - 1, l, l + 1] {
            let b = c
                .mine_regtest_block_with(Hash48([2; 48]), Vec::new(), now + adelanto)
                .unwrap();
            let (pc, pp) = (presync(&c, &b, now), cadena(&mut c, &b, now));
            assert_eq!(pc, pp, "altura {h}, adelanto {adelanto}");
            assert_eq!(pc, adelanto <= l, "altura {h}, adelanto {adelanto}");
        }
        // Se avanza la cadena con un bloque en hora.
        let b = c
            .mine_regtest_block_with(Hash48([1; 48]), Vec::new(), G + h * 120)
            .unwrap();
        c.process_block(&b, now).unwrap();
        assert_eq!(c.height(), h);
    }
}

/// `getauxblock` / `submitauxblock`: la plantilla lleva la hora de quien la pidió. Si es más
/// adelantada que el límite de esa altura, `submitauxblock` la rechaza (y no la consume).
#[test]
fn bloques_auxpow_con_el_mismo_limite() {
    let mut c = chain();
    let mp = Mempool::default();
    let mut t = AuxTemplates::default();
    for h in 1..=H + 2 {
        // El reloj avanza: la hora del bloque anterior (adelantada) no condiciona la MTP.
        let now = G + 1_000_000 * h;
        let l = max_future_secs(&params(), h);
        for adelanto in [l + 1, l] {
            let w = t.create(&c, &mp, Hash48([3; 48]), now + adelanto).unwrap();
            assert_eq!(w.height, h);
            let aux = merge_mine(&w.commitment, w.target);
            let r = t.submit(&mut c, &w.id, aux, now);
            if adelanto <= l {
                assert_eq!(r, Ok(w.id), "altura {h}");
            } else {
                let e = r.unwrap_err();
                assert!(e.contains("futuro"), "altura {h}: {e}");
                assert!(c.entry(&w.id).is_none());
            }
        }
        assert_eq!(c.height(), h);
    }
}
