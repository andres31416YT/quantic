//! Condiciones de consenso que ninguna prueba vigilaba: los huecos de prioridad alta de
//! `docs/auditoria/lista-verificacion.md`. Cada prueba cambia una sola cosa de un caso válido, que
//! se comprueba antes. H9, H12, H15, H16 y parte de H14 están junto a su código (`hybrid.rs`,
//! `encode.rs` y `quantic-ckp`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::{collections::HashMap, sync::Arc};

use quantic_chainstate::Chain;
use quantic_consensus::{
    BlockError, ChainParams, UtxoView,
    auxpow::AuxPowError,
    commit_reveal::{CommitIndex, CommitRecord},
    emission::subsidy,
    genesis::REGTEST_GENESIS_TIME as T0,
    pow::{meets_target, target_from_bits},
    validation::{BlockContext, Coin, check_block, check_header, check_tx_basic, connect_block},
};
use quantic_crypto::{hash::sha256d, ids, slhdsa};
use quantic_primitives::{
    Amount, Block, Decodable, DecodeError, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut,
    Witness,
};
use quantic_script::{Leaf, sighash::sighash, verify::RECOVERY_CTX};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, merge_mine, mine};

const H: u64 = 1_000;
const VALOR: u64 = 100_000;

struct Vista(HashMap<OutPoint, Coin>);
impl UtxoView for Vista {
    fn coin(&self, op: &OutPoint) -> Option<Coin> {
        self.0.get(op).cloned()
    }
}

struct SinCommits;
impl CommitIndex for SinCommits {
    fn oldest_commit(&self, _: &Hash48) -> Option<CommitRecord> {
        None
    }
}

/// Hoja de versión desconocida: en consenso se gasta sin firma, así cada caso falla solo por lo
/// que se prueba.
fn libre() -> Leaf {
    Leaf::Unknown {
        version: 0x42,
        data: b"hueco".to_vec(),
    }
}

fn op(n: u8) -> OutPoint {
    OutPoint {
        txid: Hash48([n; 48]),
        vout: 0,
    }
}

fn moneda(altura: u64, coinbase: bool) -> Coin {
    Coin {
        out: TxOut::pay(Amount(VALOR), libre().hash()),
        height: altura,
        coinbase,
    }
}

/// UTXO con las monedas 1 y 2, de [`VALOR`] cada una.
fn vista() -> Vista {
    Vista([(op(1), moneda(1, false)), (op(2), moneda(1, false))].into())
}

fn gasta(origen: OutPoint, salidas: &[u64]) -> Transaction {
    Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: origen,
            sequence: u32::MAX,
            witness: Witness(vec![libre().encode(), Vec::new()]),
        }],
        outputs: salidas
            .iter()
            .map(|v| TxOut::pay(Amount(*v), Hash48([9; 48])))
            .collect(),
        lock_time: 0,
        extensions: Vec::new(),
    }
}

fn cb(altura: u64, valor: u64) -> Transaction {
    coinbase(altura, valor, Hash48([3; 48]))
}

fn bloque(txs: Vec<Transaction>) -> Block {
    mine(&ChainParams::regtest(), Hash48([7; 48]), T0 + 1, txs)
}

fn ctx(p: &ChainParams) -> BlockContext<'_> {
    BlockContext {
        params: p,
        height: H,
        median_time_past: T0,
        now: T0 + 1_000,
        expected_bits: p.pow_limit_bits,
        base_fee: 1,
        size_limits: (4_000_000, 4_000_000),
        emergency: false,
        commits: Some(&SinCommits),
        mtp: None,
    }
}

/// `check_block` y `connect_block`, como al conectar en la cadena. Devuelve lo quemado.
fn valida(b: &Block, v: &Vista, c: &BlockContext<'_>) -> Result<u64, BlockError> {
    check_block(b, c)?;
    connect_block(b, v, c).map(|s| s.burned)
}

#[test]
fn h1_dos_tx_del_bloque_no_gastan_la_misma_moneda() {
    let p = ChainParams::regtest();
    let con = |segunda| {
        bloque(vec![
            cb(H, 1),
            gasta(op(1), &[VALOR - 10_000]),
            gasta(segunda, &[VALOR - 20_000]),
        ])
    };
    valida(&con(op(2)), &vista(), &ctx(&p)).unwrap();
    assert_eq!(
        valida(&con(op(1)), &vista(), &ctx(&p)),
        Err(BlockError::MissingInput)
    );
}

#[test]
fn h2_ninguna_tx_paga_mas_de_lo_que_gasta() {
    let p = ChainParams::regtest();
    // La segunda cubre de sobra la base de las dos (C10 se cobra al bloque entero).
    let con = |salida| {
        bloque(vec![
            cb(H, 1),
            gasta(op(1), &[salida]),
            gasta(op(2), &[VALOR - 50_000]),
        ])
    };
    valida(&con(VALOR), &vista(), &ctx(&p)).unwrap();
    assert_eq!(
        valida(&con(VALOR + 1), &vista(), &ctx(&p)),
        Err(BlockError::BadAmounts)
    );
}

#[test]
fn h3_la_coinbase_madura_a_los_100_bloques() {
    let p = ChainParams::regtest();
    let b = bloque(vec![cb(H, 1), gasta(op(1), &[VALOR - 10_000])]);
    let con = |altura, coinbase| Vista([(op(1), moneda(altura, coinbase))].into());
    valida(&b, &con(H - 100, true), &ctx(&p)).unwrap();
    assert_eq!(
        valida(&b, &con(H - 99, true), &ctx(&p)),
        Err(BlockError::Immature)
    );
    // Solo vale para las coinbase.
    valida(&b, &con(H - 99, false), &ctx(&p)).unwrap();
}

#[test]
fn h4_la_coinbase_es_la_primera_la_unica_y_lleva_la_altura() {
    let p = ChainParams::regtest();
    let revisa = |txs| check_block(&bloque(txs), &ctx(&p));
    let pago = || gasta(op(1), &[1]);
    assert_eq!(revisa(vec![cb(H, 1), pago()]), Ok(()));
    // La primera no es coinbase, aunque su `lock_time` sea la altura. Va sin testigo, como una
    // coinbase: lo único que falla es que gasta una moneda.
    let mut primera = pago();
    primera.lock_time = H as u32;
    primera.inputs[0].witness = Witness::default();
    let malos = [
        vec![],
        vec![primera.clone()],
        vec![primera, cb(H, 1)],
        vec![cb(H, 1), cb(H, 2)],
        vec![cb(H - 1, 1)],
        vec![cb(H + 1, 1)],
    ];
    for (i, txs) in malos.into_iter().enumerate() {
        assert_eq!(revisa(txs), Err(BlockError::BadCoinbase), "caso {i}");
    }
}

#[test]
fn h5_el_subsidio_se_cobra_con_la_penalizacion_descontada() {
    let p = ChainParams::regtest();
    let s = bloque(vec![cb(H, 1)]).to_bytes().len() as u64;
    // Zona libre de 4/5 del bloque: el exceso es 1/4 y la penalización, 1/16 del subsidio.
    let libre = s * 4 / 5;
    let multa = u128::from(subsidy(H)) * u128::from(s - libre).pow(2) / u128::from(libre).pow(2);
    let multa = u64::try_from(multa).unwrap();
    assert!(multa > 0 && multa < subsidy(H));
    let con = |valor, limites| {
        let mut c = ctx(&p);
        c.size_limits = limites;
        valida(&bloque(vec![cb(H, valor)]), &vista(), &c)
    };
    assert_eq!(con(subsidy(H), (4 * s, s)), Ok(0));
    assert_eq!(con(subsidy(H) - multa, (4 * s, libre)), Ok(multa));
    for de_mas in [subsidy(H) - multa + 1, subsidy(H)] {
        assert_eq!(con(de_mas, (4 * s, libre)), Err(BlockError::BadCoinbase));
    }
}

#[test]
fn h6_un_encabezado_sin_trabajo_no_vale() {
    let p = ChainParams::regtest();
    let mut b = bloque(vec![cb(H, 1)]);
    let id = ids::block_id(&b.header);
    assert_eq!(check_header(&b, &ctx(&p)), Ok(id));
    sin_trabajo(&mut b);
    assert_eq!(check_header(&b, &ctx(&p)), Err(BlockError::BadPow));
}

/// Cambia el nonce hasta que el hash no llegue al objetivo.
fn sin_trabajo(b: &mut Block) {
    let t = target_from_bits(b.header.bits).unwrap();
    while meets_target(&sha256d(&b.header.to_bytes()), t) {
        b.header.nonce += 1;
    }
}

#[test]
fn h7_check_header_comprueba_la_auxpow() {
    let p = ChainParams::regtest();
    let mut b = bloque(vec![cb(H, 1)]);
    // Sin trabajo propio: el que cuenta es el del bloque de Bitcoin.
    sin_trabajo(&mut b);
    let id = ids::block_id(&b.header);
    let t = target_from_bits(b.header.bits).unwrap();
    let aux = |id: &Hash48| merge_mine(&[p.auxpow_tag, &id.0[..]].concat(), t.to_be_bytes());
    let mut con = |a| {
        b.aux_pow = Some(a);
        check_header(&b, &ctx(&p))
    };
    assert_eq!(con(aux(&id)), Ok(id));
    let error = |e| Err(BlockError::AuxPow(e));
    assert_eq!(
        con(aux(&Hash48([1; 48]))),
        error(AuxPowError::BadCommitment)
    );
    let mut otra_rama = aux(&id);
    otra_rama.coinbase_branch[0].0[0] ^= 1;
    assert_eq!(con(otra_rama), error(AuxPowError::BadBranch));
    let mut floja = aux(&id);
    while meets_target(&sha256d(&floja.parent_header), t) {
        floja.parent_header[76] += 1;
    }
    assert_eq!(con(floja), error(AuxPowError::InsufficientWork));
}

#[test]
fn h8_un_testigo_alterado_no_coincide_con_la_raiz() {
    let p = ChainParams::regtest();
    let mut b = bloque(vec![cb(H, 1), gasta(op(1), &[VALOR - 10_000])]);
    valida(&b, &vista(), &ctx(&p)).unwrap();
    // Un elemento más: para esta hoja el gasto sigue siendo válido y el txid no cambia.
    b.txs[1].inputs[0].witness.0.push(vec![1]);
    assert_eq!(ids::tx_merkle_root(&b), b.header.merkle_root);
    assert_eq!(check_block(&b, &ctx(&p)), Err(BlockError::BadMerkle));
}

#[test]
fn h10_la_hoja_de_recuperacion_no_vale_en_un_bloque_con_la_valvula_apagada() {
    let p = ChainParams::regtest();
    let (params, semilla) = (slhdsa::Params::Sha2_192s, [0x33; 96]);
    let hoja = Leaf::Recovery {
        params,
        pk: slhdsa::public_from_seed(params, &semilla),
    };
    let gastada = TxOut::pay(Amount(VALOR), hoja.hash());
    let mut tx = gasta(op(1), &[VALOR - 50_000]);
    let msg = sighash(&tx, 0, std::slice::from_ref(&gastada), &hoja.hash());
    let firma = slhdsa::sign(params, &semilla, &msg.0, RECOVERY_CTX).unwrap();
    tx.inputs[0].witness = Witness(vec![hoja.encode(), Vec::new(), firma]);
    let b = bloque(vec![cb(H, 1), tx]);
    let mut m = moneda(1, false);
    m.out = gastada;
    let v = Vista([(op(1), m)].into());
    let mut c = ctx(&p);
    c.emergency = true;
    valida(&b, &v, &c).unwrap();
    c.emergency = false;
    assert_eq!(valida(&b, &v, &c), Err(BlockError::Script(1, 0)));
}

/// El objetivo de la base es la mitad del límite **duro**. Con límites chicos, el duro (1,25 ×
/// mediana) y la zona libre (la mediana) son distintos, y la base calculada a mano los separa.
#[test]
fn h11_el_objetivo_de_la_base_sale_del_limite_duro() {
    let mut p = ChainParams::regtest();
    p.min_block_bytes = 1;
    p.max_block_bytes = 1_000_000;
    let mut c = Chain::open(Arc::new(MemoryStore::default()), p).unwrap();
    let mut tam = vec![c.tip().unwrap().size];
    let (mut duro, mut libre) = (1u64, 1u64);
    let sigue = |base: u64, usado: u64, limite: u64| {
        let o = i128::from(limite / 2);
        let d = i128::from(base) * (i128::from(usado) - o) / o / 8;
        u64::try_from(i128::from(base) + d.max(1)).unwrap()
    };
    for h in 1..=60u64 {
        let b = mine(
            c.params(),
            c.tip().unwrap().id,
            T0 + h * 120,
            vec![cb(h, subsidy(h))],
        );
        assert!(c.process_block(&b, T0 + 100_000).unwrap().failed.is_empty());
        let usado = b.to_bytes().len() as u64;
        tam.push(usado);
        let mut orden = tam.clone();
        orden.sort_unstable();
        let mediana = orden[orden.len() / 2];
        assert!(usado > mediana * 5 / 4 / 2, "siempre sube");
        duro = sigue(duro, usado, mediana * 5 / 4);
        libre = sigue(libre, usado, mediana);
        assert_eq!(c.next_block_base_fee(), Some(duro), "altura {h}");
    }
    assert!(libre > duro, "la prueba distingue los dos límites");
}

#[test]
fn h13_el_marcador_de_auxpow_es_0_o_1() {
    let b = bloque(vec![cb(H, 1)]);
    let mut bytes = b.to_bytes();
    let marcador = b.header.to_bytes().len();
    assert_eq!(bytes[marcador], 0);
    assert_eq!(Block::from_bytes(&bytes), Ok(b));
    for m in 2..=u8::MAX {
        bytes[marcador] = m;
        assert_eq!(
            Block::from_bytes(&bytes),
            Err(DecodeError::Invalid("marcador AuxPoW"))
        );
    }
}

#[test]
fn h14_las_salidas_de_una_tx_no_suman_mas_del_tope() {
    const TOPE: u64 = 3_000_000_000_000_000; // 30 M QTIC
    assert_eq!(check_tx_basic(&gasta(op(1), &[TOPE - 1, 1])), Ok(()));
    for salidas in [&[TOPE, 1][..], &[TOPE + 1], &[u64::MAX, 1]] {
        assert_eq!(
            check_tx_basic(&gasta(op(1), salidas)),
            Err(BlockError::BadAmounts),
            "{salidas:?}"
        );
    }
}
