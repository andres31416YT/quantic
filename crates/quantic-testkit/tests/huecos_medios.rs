//! Condiciones de consenso que ninguna prueba vigilaba: los huecos de prioridad media de
//! `docs/auditoria/lista-verificacion.md`. H20 a H23 y H26 están junto a su código (`chain.rs`,
//! `reorg.rs`, `tx.rs`, `genesis.rs` y `mldsa.rs`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::{cell::RefCell, sync::Arc};

use quantic_chainstate::{Chain, ChainError, ChainState};
use quantic_consensus::{
    BlockError, ChainParams, UtxoView,
    commit_reveal::{CommitIndex, CommitRecord, commit_key, commitment},
    emission::subsidy,
    genesis::{REGTEST_GENESIS_TIME as T0, genesis},
    validation::{BlockContext, Coin, ConnectSummary, connect_block},
};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Block, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::{KvStore, MemoryStore};
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::builder::{commitment as direccion, sign_input};

const H: u64 = 1_000;
const VALOR: u64 = 1_000_000;
const NOW: u64 = T0 + 100_000;

fn ctx(p: &ChainParams) -> BlockContext<'_> {
    BlockContext {
        params: p,
        height: H,
        median_time_past: T0,
        now: NOW,
        expected_bits: p.pow_limit_bits,
        base_fee: 1,
        size_limits: (4_000_000, 4_000_000),
        emergency: false,
        commits: None,
        mtp: None,
    }
}

fn gasta(origen: OutPoint) -> Transaction {
    Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: origen,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(VALOR / 2), Hash48([9; 48]))],
        lock_time: 0,
        extensions: Vec::new(),
    }
}

/// Toda moneda existe, vale [`VALOR`] y es de la dirección dada.
struct Todas(Hash48);
impl UtxoView for Todas {
    fn coin(&self, _: &OutPoint) -> Option<Coin> {
        Some(Coin {
            out: TxOut::pay(Amount(VALOR), self.0),
            height: 1,
            coinbase: false,
        })
    }
}

/// Índice que pasa al commit siguiente en cada consulta. El real no lo hace: no ve lo que consume
/// el propio bloque.
struct Avanza(RefCell<Vec<CommitRecord>>);
impl CommitIndex for Avanza {
    fn oldest_commit(&self, _: &Hash48) -> Option<CommitRecord> {
        let mut l = self.0.borrow_mut();
        (!l.is_empty()).then(|| l.remove(0))
    }
}

/// Con el índice real, `C` ya impide que dos tx usen el mismo commit. Esto prueba la otra barrera:
/// una clave da para una sola tx por bloque, aunque el índice ofreciera un commit para cada una.
#[test]
fn h17_una_hoja_se_revela_en_una_sola_tx_por_bloque() {
    let p = ChainParams::regtest();
    let k = test_keys(0);
    let hoja = k.leaf_a().hash();
    let txs: Vec<Transaction> = [1u8, 2]
        .into_iter()
        .map(|n| {
            let mut t = gasta(OutPoint {
                txid: Hash48([n; 48]),
                vout: 0,
            });
            let gastada = TxOut::pay(Amount(VALOR), direccion(&k));
            sign_input(&mut t, 0, std::slice::from_ref(&gastada), &k).unwrap();
            t
        })
        .collect();
    let conecta = |txs: &[Transaction]| {
        let commits = txs
            .iter()
            .map(|t| CommitRecord {
                height: 1,
                tx_index: 0,
                vout: 0,
                c: commitment(&ids::txid(t), &hoja),
            })
            .collect();
        let idx = Avanza(RefCell::new(commits));
        let mut c = ctx(&p);
        c.emergency = true;
        c.commits = Some(&idx);
        let mut todas = vec![coinbase(H, 1, Hash48([3; 48]))];
        todas.extend_from_slice(txs);
        let b = mine(&p, Hash48([7; 48]), T0 + 1, todas);
        connect_block(&b, &Todas(direccion(&k)), &c).map(|s| s.commits_used)
    };
    // Cada una por su cuenta vale; las dos juntas, no.
    assert_eq!(conecta(&txs[..1]), Ok(vec![commit_key(&hoja)]));
    assert_eq!(conecta(&txs[1..]), Ok(vec![commit_key(&hoja)]));
    assert_eq!(conecta(&txs), Err(BlockError::MissingCommit));
}

const CLAVE: Hash48 = Hash48([0xAA; 48]);

/// Estado con bloques ya validados: aquí solo importa cómo se aplican y se deshacen.
struct Estado {
    s: ChainState,
    p: ChainParams,
}

impl Estado {
    fn nuevo() -> Self {
        let s = ChainState::new(Arc::new(MemoryStore::default()));
        s.set_genesis(&Hash48([1; 48])).unwrap();
        Self {
            s,
            p: ChainParams::regtest(),
        }
    }

    /// Aplica un bloque que consume `usa` commits de [`CLAVE`] y agrega los de `nuevos` (sus `C`).
    fn aplica(&self, usa: usize, nuevos: &[u8]) -> Block {
        let (id, h) = self.s.tip().unwrap().unwrap();
        let mut cb = coinbase(h + 1, 1, Hash48([3; 48]));
        cb.outputs.extend(
            nuevos
                .iter()
                .map(|c| TxOut::commit(CLAVE, Hash48([*c; 48]))),
        );
        let b = mine(&self.p, id, T0 + h + 1, vec![cb]);
        let resumen = ConnectSummary {
            commits_used: vec![CLAVE; usa],
            ..Default::default()
        };
        self.s.apply_block(&b, h + 1, &resumen).unwrap();
        b
    }

    /// `C` del commit pendiente más antiguo.
    fn primero(&self) -> Option<u8> {
        self.s.oldest_commit(&CLAVE).map(|r| r.c.0[0])
    }

    /// Consume todos los pendientes, de uno en uno.
    fn vacia(&self) -> Vec<u8> {
        std::iter::from_fn(|| {
            let c = self.primero()?;
            self.aplica(1, &[]);
            Some(c)
        })
        .collect()
    }
}

#[test]
fn h18_solo_se_guardan_8_commits_por_clave() {
    // El noveno y el décimo llegan en el mismo bloque que el octavo, y uno más después.
    let e = Estado::nuevo();
    for c in 1..=7 {
        e.aplica(0, &[c]);
    }
    e.aplica(0, &[8, 9, 10]);
    e.aplica(0, &[11]);
    assert_eq!(e.vacia(), [1, 2, 3, 4, 5, 6, 7, 8]);
    // Con sitio libre se vuelven a guardar.
    e.aplica(0, &[12]);
    assert_eq!(e.vacia(), [12]);
}

#[test]
fn h19_deshacer_devuelve_el_commit_al_principio() {
    let e = Estado::nuevo();
    e.aplica(0, &[1]);
    e.aplica(0, &[2]);
    e.aplica(0, &[3]);
    let antes = e.s.tip().unwrap().unwrap();
    // Consume dos y agrega uno.
    let b = e.aplica(2, &[4]);
    assert_eq!(e.primero(), Some(3));
    e.s.undo_block(&b, antes).unwrap();
    assert_eq!(e.s.tip().unwrap(), Some(antes));
    assert_eq!(
        e.vacia(),
        [1, 2, 3],
        "en su orden, y sin el del bloque deshecho"
    );
}

#[test]
fn h24_la_coinbase_del_genesis_no_se_puede_gastar() {
    let p = ChainParams::regtest();
    let mut c = Chain::open(Arc::new(MemoryStore::default()), p.clone()).unwrap();
    let b1 = mine(
        &p,
        c.tip().unwrap().id,
        T0 + 120,
        vec![coinbase(1, subsidy(1), Hash48([3; 48]))],
    );
    c.process_block(&b1, NOW).unwrap();
    let salida = |b: &Block| OutPoint {
        txid: ids::txid(&b.txs[0]),
        vout: 0,
    };
    let g = genesis(&p).unwrap();
    assert!(g.txs[0].outputs[0].value.0 > 0);
    assert!(c.state().coin(&salida(&b1)).is_some());
    assert_eq!(c.state().coin(&salida(&g)), None);
    // Gastarla no llega ni a mirar la madurez o la firma. La del bloque 1 sí llega a la firma.
    let con = |op| {
        let b = mine(
            &p,
            Hash48([7; 48]),
            T0 + 1,
            vec![coinbase(H, 1, Hash48([3; 48])), gasta(op)],
        );
        connect_block(&b, c.state(), &ctx(&p)).map(|_| ())
    };
    assert_eq!(con(salida(&b1)), Err(BlockError::Script(1, 0)));
    assert_eq!(con(salida(&g)), Err(BlockError::MissingInput));
}

/// El cuerpo es el del encabezado y no vale: el id queda inválido para siempre, también después de
/// reabrir la base, y sus hijos no entran.
#[test]
fn h25_un_bloque_que_no_pasa_check_block_queda_marcado() {
    let p = ChainParams::regtest();
    let base: Arc<dyn KvStore> = Arc::new(MemoryStore::default());
    let mut c = Chain::open(base.clone(), p.clone()).unwrap();
    let g = c.tip().unwrap().id;
    let con = |padre, altura: u64| {
        mine(
            &p,
            padre,
            T0 + 120 * altura,
            vec![coinbase(altura, 1, Hash48([3; 48]))],
        )
    };
    let malo = con(g, 2); // la coinbase dice altura 2 y el bloque es el 1
    let id = ids::block_id(&malo.header);
    assert!(matches!(
        c.accept_block(&malo, NOW),
        Err(ChainError::Invalid(BlockError::BadCoinbase))
    ));
    for _ in 0..2 {
        assert!(c.entry(&id).unwrap().failed());
        assert!(matches!(
            c.accept_block(&malo, NOW),
            Err(ChainError::KnownInvalid)
        ));
        assert!(matches!(
            c.accept_block(&con(id, 2), NOW),
            Err(ChainError::FailedAncestor)
        ));
        c = Chain::open(base.clone(), p.clone()).unwrap();
    }
    c.process_block(&con(g, 1), NOW).unwrap();
    assert_eq!(c.height(), 1);
}
