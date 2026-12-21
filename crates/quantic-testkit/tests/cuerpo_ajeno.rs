//! El id de un bloque no compromete todo lo que viaja con él. Un par puede reenviar el encabezado
//! de un bloque honesto con otro cuerpo, otro testigo de coinbase u otra AuxPoW: el nodo lo
//! descarta, el bloque honesto sigue entrando (C19) y todos los nodos miden lo mismo (C8, C10).
use std::sync::Arc;

use quantic_chainstate::{Chain, ChainError};
use quantic_consensus::{
    BlockError, ChainParams,
    auxpow::AuxPowError,
    blocksize::{block_bytes, block_cost},
    emission::subsidy,
    genesis::REGTEST_GENESIS_TIME as T0,
    pow::{meets_target, target_from_bits},
};
use quantic_crypto::{hash::sha256d, ids};
use quantic_primitives::{
    AuxPow, Block, Decodable, Encodable, Hash32, Hash48, block::MAX_AUXPOW_BYTES,
};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, merge_mine, mine};

const NOW: u64 = T0 + 1_000_000;

fn nodo() -> Chain {
    Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap()
}

fn bloque(c: &Chain) -> Block {
    let t = c.tip().unwrap();
    let h = t.height + 1;
    let cb = coinbase(h, subsidy(h), Hash48([1; 48]));
    mine(c.params(), t.id, T0 + h * 120, vec![cb])
}

fn auxpow(c: &Chain, b: &Block) -> AuxPow {
    let compromiso = [c.params().auxpow_tag, &ids::block_id(&b.header).0[..]].concat();
    let target = target_from_bits(b.header.bits).unwrap();
    merge_mine(&compromiso, target.to_be_bytes())
}

/// Manda `b` alterado y después el honesto: el alterado da `esperado` sin marcar el id, y el
/// honesto conecta. Se prueba con el encabezado desconocido y ya conocido.
fn no_envenena(altera: impl Fn(&mut Block), esperado: impl Fn(&BlockError) -> bool) {
    for encabezado_antes in [false, true] {
        let mut c = nodo();
        let b = bloque(&c);
        let id = ids::block_id(&b.header);
        if encabezado_antes {
            c.accept_header(&b.header, None, NOW).unwrap();
        }
        let mut m = b.clone();
        altera(&mut m);
        assert_eq!(ids::block_id(&m.header), id, "mismo encabezado");
        match c.process_block(&m, NOW) {
            Err(ChainError::Invalid(e)) => assert!(esperado(&e), "{e:?}"),
            otro => panic!("{otro:?}"),
        }
        assert_eq!(c.height(), 0);
        assert!(!c.entry(&id).is_some_and(|e| e.failed()));
        c.process_block(&b, NOW).unwrap();
        assert_eq!(c.tip().unwrap().id, id);
    }
}

#[test]
fn cuerpo_que_no_es_el_del_encabezado() {
    let raiz = |e: &BlockError| *e == BlockError::BadMerkle;
    no_envenena(|b| b.txs.clear(), raiz);
    no_envenena(|b| b.txs.push(b.txs[0].clone()), raiz);
    no_envenena(|b| b.txs[0].lock_time += 1, raiz);
    // Más grande que el límite: antes se rechazaba por tamaño, sin mirar la raíz.
    no_envenena(
        |b| b.txs[0].outputs = vec![b.txs[0].outputs[0].clone(); 80_000],
        raiz,
    );
}

#[test]
fn testigo_de_la_coinbase() {
    let testigo = |e: &BlockError| *e == BlockError::CoinbaseWitness;
    let con = |w: Vec<Vec<u8>>| move |b: &mut Block| b.txs[0].inputs[0].witness.0 = w.clone();
    no_envenena(con(vec![Vec::new()]), testigo);
    no_envenena(con(vec![vec![3, 0, 255]]), testigo); // «255 firmas» para C23
    no_envenena(con(vec![vec![0; 32 * 1024]; 16]), testigo);
}

#[test]
fn auxpow_basura_con_el_encabezado_ya_conocido() {
    no_envenena(
        |b| {
            b.aux_pow = Some(AuxPow {
                parent_coinbase: vec![7; 100_000],
                coinbase_branch: vec![Hash32([0; 32]); 32],
                parent_header: [9; 80],
            });
        },
        |e| matches!(e, BlockError::AuxPow(_)),
    );
}

/// Un bloque con AuxPoW que llega sin ella no vale por su propio trabajo, y tampoco se marca.
#[test]
fn encabezado_conocido_por_auxpow_y_bloque_sin_ella() {
    let mut c = nodo();
    let mut b = bloque(&c);
    let target = target_from_bits(b.header.bits).unwrap();
    // Un nonce que no cumple el objetivo por sí solo.
    while meets_target(&sha256d(&b.header.to_bytes()), target) {
        b.header.nonce += 1;
    }
    let id = ids::block_id(&b.header);
    let aux = auxpow(&c, &b);
    c.accept_header(&b.header, Some(&aux), NOW).unwrap();
    assert!(matches!(
        c.process_block(&b, NOW),
        Err(ChainError::Invalid(BlockError::BadPow))
    ));
    b.aux_pow = Some(aux);
    c.process_block(&b, NOW).unwrap();
    assert_eq!(c.tip().unwrap().id, id);
}

/// Dos nodos reciben el mismo bloque, uno minado directo y otro con una AuxPoW válida: miden el
/// mismo tamaño, el mismo costo y la misma tarifa base para el siguiente.
#[test]
fn la_auxpow_no_cambia_las_reglas_del_siguiente_bloque() {
    let (mut x, mut y) = (nodo(), nodo());
    for _ in 0..3 {
        let b = bloque(&x);
        let mut con = b.clone();
        con.aux_pow = Some(auxpow(&x, &b));
        assert!(con.to_bytes().len() > b.to_bytes().len());
        assert_eq!(block_bytes(&b), b.to_bytes().len() as u64);
        assert_eq!(block_bytes(&con), block_bytes(&b));
        assert_eq!(block_cost(&con), block_cost(&b));
        x.process_block(&b, NOW).unwrap();
        y.process_block(&con, NOW).unwrap();
        let (tx, ty) = (x.tip().unwrap(), y.tip().unwrap());
        assert_eq!((tx.id, tx.size, tx.vbytes), (ty.id, ty.size, ty.vbytes));
        assert_eq!(x.next_block_base_fee(), y.next_block_base_fee());
    }
}

/// AuxPoW válida para `id` (coinbase de `largo` bytes, rama de `niveles`), con el trabajo hecho.
fn auxpow_de(c: &Chain, b: &Block, largo: usize, niveles: usize) -> AuxPow {
    let mut cb = [c.params().auxpow_tag, &ids::block_id(&b.header).0[..]].concat();
    cb.resize(largo, 0);
    let rama = vec![Hash32([0x42; 32]); niveles];
    let raiz = rama
        .iter()
        .fold(sha256d(&cb), |h, s| sha256d(&[h.0, s.0].concat()));
    let mut enc = [0u8; 80];
    enc[36..68].copy_from_slice(&raiz.0);
    let target = target_from_bits(b.header.bits).unwrap();
    while !meets_target(&sha256d(&enc), target) {
        enc[76] += 1;
    }
    AuxPow {
        parent_coinbase: cb,
        coinbase_branch: rama,
        parent_header: enc,
    }
}

/// La AuxPoW no cuenta en el tamaño del bloque, pero tiene topes propios: justo en el tope vale,
/// y un byte o un nivel más, no. Se exigen al validar y al decodificar.
#[test]
fn topes_propios_de_la_auxpow() {
    let c = nodo();
    let b = bloque(&c);
    let con = |largo, niveles| Block {
        aux_pow: Some(auxpow_de(&c, &b, largo, niveles)),
        ..b.clone()
    };
    let justo = con(100_000, 32);
    let mut n = nodo();
    n.process_block(&justo, NOW).unwrap();
    assert_eq!(n.height(), 1);
    assert_eq!(n.tip().unwrap().size, b.to_bytes().len() as u64);
    assert_eq!(Block::from_bytes(&justo.to_bytes()).unwrap(), justo);
    let mide = justo.aux_pow.as_ref().unwrap().to_bytes().len();
    assert_eq!((mide, MAX_AUXPOW_BYTES), (101_110, 101_110));

    for (largo, niveles) in [(100_001, 0), (56, 33), (100_001, 33)] {
        let m = con(largo, niveles);
        assert!(
            Block::from_bytes(&m.to_bytes()).is_err(),
            "{largo} {niveles}"
        );
        // Aunque el trabajo, el compromiso y la rama sean buenos. Y el id no queda marcado.
        no_envenena(
            |x| x.aux_pow = Some(auxpow_de(&c, x, largo, niveles)),
            |e| *e == BlockError::AuxPow(AuxPowError::TooLarge),
        );
    }
}

/// El bloque más grande con la AuxPoW más grande cabe en un mensaje entre pares.
#[test]
fn bloque_y_auxpow_en_el_tope_caben_en_una_trama() {
    for p in [ChainParams::mainnet(), ChainParams::testnet()] {
        let peor = p.max_block_bytes + MAX_AUXPOW_BYTES;
        assert!(peor + 64 * 1024 <= quantic_p2p::MAX_MESSAGE_BYTES as u64);
    }
}
