//! Parámetros congelados fuera de `quantic-consensus`: S12 (política de la mempool) y S13
//! (confirmaciones de la cartera). El resto está en
//! `quantic-consensus/tests/parametros_congelados.rs`. Si falla, alguien cambió un parámetro
//! fijado el 5-dic-2026: hay que decidirlo a propósito y cambiar aquí el valor en el mismo PR.

use quantic_wallet::policy::ConfirmationPolicy;

/// S12: full-RBF y CPFP desde el lanzamiento, con los topes de la política.
#[test]
fn s12_politica_de_la_mempool() {
    use quantic_mempool as m;
    assert_eq!(m::MIN_RELAY_TIP, 1);
    assert_eq!(m::DEFAULT_MAX_BYTES, 300 * 1024 * 1024);
    assert_eq!((m::MAX_ANCESTORS, m::MAX_DESCENDANTS), (25, 25));
    assert_eq!(
        (m::MAX_ANCESTOR_VSIZE, m::MAX_DESCENDANT_VSIZE),
        (101_000, 101_000)
    );
    assert_eq!(m::MAX_REPLACED, 100);
    assert_eq!(m::MAX_STANDARD_VSIZE, 100_000);
    assert_eq!(m::ROLLING_HALF_LIFE_BLOCKS, 360);
}

/// S13: 100 QTIC → 12 confirmaciones, 10 000 QTIC → 21, nunca menos de 7.
#[test]
fn s13_confirmaciones() {
    const COIN: u64 = 100_000_000;
    let c = ConfirmationPolicy::default();
    assert_eq!(c.medium_from, 100 * COIN);
    assert_eq!(c.large_from, 10_000 * COIN);
    assert_eq!(c.required(0), 7);
    assert_eq!(c.required(100 * COIN - 1), 7);
    assert_eq!(c.required(100 * COIN), 12);
    assert_eq!(c.required(10_000 * COIN), 21);
}
