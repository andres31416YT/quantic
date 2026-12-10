//! Regla de costo por firma (C23, L2-3): ninguna hoja mete más firmas ML-DSA-87 por bloque que
//! la 0x01. Bloques armados con firmas de relleno: `check_block` no verifica firmas, así que
//! alcanza para probar el tamaño y el costo.
use quantic_consensus::{
    ChainParams,
    blocksize::{MLDSA_SIG_COST, block_cost, tx_cost},
    validation::{BlockContext, BlockError, check_block},
};
use quantic_primitives::Encodable;
use quantic_testkit::peor_bloque::{Hoja, peor_bloque};

const H: u64 = 10_000;

fn ctx(params: &ChainParams) -> BlockContext<'_> {
    BlockContext {
        params,
        height: H,
        median_time_past: 0,
        now: 2,
        expected_bits: params.pow_limit_bits,
        base_fee: 1,
        size_limits: (params.max_block_bytes, params.max_block_bytes),
        emergency: false,
        commits: None,
        mtp: None,
    }
}

#[test]
fn el_costo_por_firma_es_la_entrada_0x01_mas_chica() {
    let p = ChainParams::mainnet();
    let b = peor_bloque(Hoja::Hibrida, H, p.pow_limit_bits, 200_000, false, None);
    let tx = &b.block.txs[1];
    assert!(tx.inputs.len() > 2);
    let mut one = tx.clone();
    one.inputs.truncate(1);
    let mut two = tx.clone();
    two.inputs.truncate(2);
    let per_input = (two.to_bytes().len() - one.to_bytes().len()) as u64;
    assert_eq!(per_input, MLDSA_SIG_COST);
    assert_eq!(MLDSA_SIG_COST, 7_380);
    // Una tx de hojas 0x01 cuesta siempre sus bytes.
    for t in [&one, &two, tx] {
        assert_eq!(tx_cost(t), t.to_bytes().len() as u64);
    }
}

#[test]
fn peor_bloque_0x01_no_cambia() {
    let p = ChainParams::mainnet();
    let b = peor_bloque(
        Hoja::Hibrida,
        H,
        p.pow_limit_bits,
        p.max_block_bytes,
        false,
        None,
    );
    assert_eq!(block_cost(&b.block), b.block.to_bytes().len() as u64);
    assert_eq!(check_block(&b.block, &ctx(&p)), Ok(()));
    // Con la regla, el constructor arma exactamente el mismo bloque.
    let c = peor_bloque(
        Hoja::Hibrida,
        H,
        p.pow_limit_bits,
        p.max_block_bytes,
        false,
        Some(MLDSA_SIG_COST),
    );
    assert_eq!(c.block, b.block);
    assert_eq!(b.firmas, 1_083);
}

#[test]
fn la_hoja_0x03_no_mete_mas_firmas_que_la_0x01() {
    let p = ChainParams::mainnet();
    let max = p.max_block_bytes;
    let h01 = peor_bloque(Hoja::Hibrida, H, p.pow_limit_bits, max, false, None);
    // Sin la regla: 12-de-12 más relleno 0x01 metía 1 085 firmas en 8 MB.
    let sin = peor_bloque(Hoja::Politica12, H, p.pow_limit_bits, max, false, None);
    assert!(sin.firmas > h01.firmas, "{} vs {}", sin.firmas, h01.firmas);
    assert!(sin.block.to_bytes().len() as u64 <= max);
    assert!(block_cost(&sin.block) > max);
    assert_eq!(check_block(&sin.block, &ctx(&p)), Err(BlockError::TooLarge));
    // Con la regla: el peor bloque que todavía pasa no supera a la 0x01.
    let con = peor_bloque(
        Hoja::Politica12,
        H,
        p.pow_limit_bits,
        max,
        false,
        Some(MLDSA_SIG_COST),
    );
    assert!(block_cost(&con.block) <= max);
    assert_eq!(check_block(&con.block, &ctx(&p)), Ok(()));
    assert!(con.firmas <= h01.firmas, "{} vs {}", con.firmas, h01.firmas);
    eprintln!(
        "0x01: {} firmas; 0x03 sin regla: {}; 0x03 con regla: {}",
        h01.firmas, sin.firmas, con.firmas
    );
}

#[test]
fn ningun_k_le_gana_a_la_0x01() {
    // Firmas por byte de una entrada 0x03 k-de-n con hoja sola, para todo k ≤ n: el costo
    // nunca baja de k × MLDSA_SIG_COST, así que sin la regla basta con ver cuáles quedaban por
    // debajo (los que la regla ahora frena).
    let entry = |k: u64, n: u64| -> u64 {
        // prevout + sequence + nº de elementos + hoja + prueba + preimagen + selector + firmas.
        let leaf = 4 + 48 * n;
        let leaf_len = if leaf < 253 { 1 } else { 3 };
        52 + 4 + 1 + leaf_len + leaf + 1 + 1 + 3 + k * (3 + 7_315)
    };
    let mut denser = Vec::new();
    for n in 1..=16u64 {
        for k in 1..=n.min(12) {
            if entry(k, n) < k * MLDSA_SIG_COST {
                denser.push((k, n));
            }
        }
    }
    // Sin la regla, las 0x03 con muchas firmas y pocas llaves de más eran más densas.
    assert!(denser.contains(&(12, 12)));
    assert!(!denser.contains(&(1, 1)));
}
