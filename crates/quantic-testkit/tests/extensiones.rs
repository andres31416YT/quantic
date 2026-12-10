//! Extensiones de transacción (C24, L2-5) sobre la cadena real.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;

use quantic_chainstate::Chain;
use quantic_consensus::{
    ChainParams,
    emission::subsidy,
    genesis::REGTEST_GENESIS_TIME,
    validation::{BlockError, check_tx_basic},
};
use quantic_crypto::ids;
use quantic_mempool::{Mempool, MempoolError};
use quantic_node::pool::accept_ctx;
use quantic_primitives::{Amount, Extension, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
use quantic_storage::MemoryStore;
use quantic_testkit::{coinbase, mine, test_keys};
use quantic_wallet::{
    AccountKeys,
    builder::{commitment as address, sign_input},
};

const NOW: u64 = REGTEST_GENESIS_TIME + 10_000_000;

struct W {
    c: Chain,
    k: AccountKeys,
    t: u64,
    coins: Vec<(OutPoint, TxOut)>,
}

impl W {
    fn new() -> Self {
        let c = Chain::open(Arc::new(MemoryStore::default()), ChainParams::regtest()).unwrap();
        let mut w = Self {
            c,
            k: test_keys(0),
            t: REGTEST_GENESIS_TIME,
            coins: Vec::new(),
        };
        for _ in 0..105 {
            let id = w.block(Vec::new()).unwrap();
            let cb = w.c.block(&id).unwrap().unwrap().txs[0].clone();
            if w.coins.len() < 4 {
                w.coins.push((
                    OutPoint {
                        txid: ids::txid(&cb),
                        vout: 0,
                    },
                    cb.outputs[0].clone(),
                ));
            }
        }
        w
    }

    fn block(&mut self, txs: Vec<Transaction>) -> Option<Hash48> {
        self.t += 100;
        let prev = self.c.tip().unwrap().id;
        let h = self.c.height() + 1;
        let mut all = vec![coinbase(h, subsidy(h), address(&self.k))];
        all.extend(txs);
        let b = mine(self.c.params(), prev, self.t, all);
        match self.c.process_block(&b, NOW) {
            Ok(a)
                if a.failed.is_empty() && self.c.tip().unwrap().id == ids::block_id(&b.header) =>
            {
                Some(ids::block_id(&b.header))
            }
            _ => None,
        }
    }

    /// Gasta la moneda `i` con `version` y `extensions`, firmada (la firma cubre las
    /// extensiones si la versión es ≥ 2).
    fn spend(&self, i: usize, version: u32, extensions: Vec<Extension>) -> Transaction {
        let (op, out) = &self.coins[i];
        let mut tx = Transaction {
            version,
            inputs: vec![TxIn {
                prevout: *op,
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(
                Amount(out.value.0 - 1_000_000),
                address(&self.k),
            )],
            lock_time: 0,
            extensions,
        };
        sign_input(&mut tx, 0, std::slice::from_ref(out), &self.k).unwrap();
        tx
    }
}

fn ext(kind: u16, len: usize) -> Extension {
    Extension {
        kind,
        data: vec![0x5A; len],
    }
}

#[test]
fn extension_desconocida_valida_en_consenso_pero_no_estandar() {
    let mut w = W::new();
    // 0x0001 está reservada para activos nativos (borrador, no activa): hoy se ignora.
    let tx = w.spend(0, 2, vec![ext(1, 40), ext(0x7777, 100)]);
    let mut mp = Mempool::default();
    assert_eq!(
        mp.accept(tx.clone(), w.c.state(), &accept_ctx(&w.c)),
        Err(MempoolError::NonStandard("versión, extensiones o coinbase"))
    );
    // Versión 2 sin extensiones: tampoco se retransmite.
    let v2 = w.spend(1, 2, vec![]);
    assert!(matches!(
        mp.accept(v2.clone(), w.c.state(), &accept_ctx(&w.c)),
        Err(MempoolError::NonStandard(_))
    ));
    // Pero un minero puede meterlas.
    assert!(w.block(vec![tx, v2]).is_some());
}

#[test]
fn las_extensiones_estan_firmadas() {
    let mut w = W::new();
    let tx = w.spend(0, 2, vec![ext(3, 10)]);
    // Un tercero cambia, quita o agrega extensiones: la firma deja de valer.
    let mut a = tx.clone();
    a.extensions[0].data[0] ^= 1;
    let mut b = tx.clone();
    b.extensions.clear();
    let mut c = tx.clone();
    c.extensions.push(ext(9, 0));
    for t in [a, b, c] {
        assert_ne!(ids::txid(&t), ids::txid(&tx));
        assert!(w.block(vec![t]).is_none());
    }
    assert!(w.block(vec![tx]).is_some());
}

#[test]
fn extensiones_fuera_de_tope_invalidan_el_bloque() {
    let w = W::new();
    let casos: Vec<(&str, Transaction)> = vec![
        ("kind 0", w.spend(0, 2, vec![ext(0, 1)])),
        ("repetido", w.spend(0, 2, vec![ext(2, 1), ext(2, 1)])),
        ("9", w.spend(0, 2, (1..=9).map(|k| ext(k, 0)).collect())),
        ("4097 B", w.spend(0, 2, vec![ext(1, 2000), ext(2, 2097)])),
        ("versión 1", w.spend(0, 1, vec![ext(1, 1)])),
    ];
    for (qué, t) in casos {
        assert_eq!(check_tx_basic(&t), Err(BlockError::BadExtensions), "{qué}");
    }
    let mut w = w;
    // Con el mismo tope justo, vale.
    let ok = w.spend(0, 2, (1..=8).map(|k| ext(k, 512)).collect());
    assert_eq!(check_tx_basic(&ok), Ok(()));
    // Un bloque con una de ellas en memoria no conecta.
    let bad = w.spend(1, 2, vec![ext(0, 1)]);
    assert!(w.block(vec![bad]).is_none());
    assert!(w.block(vec![ok]).is_some());
}

// ------------------------------------------------ firma v1 ≠ firma v2 (vectores)

fn verify_all(tx: &Transaction, spent: &[TxOut]) -> Result<(), quantic_script::ScriptError> {
    (0..tx.inputs.len()).try_for_each(|i| {
        quantic_script::verify_input(tx, i, spent, quantic_script::ScriptFlags::default())
    })
}

/// Casos con firmas reales: cada tx firmada en un dominio, y la misma tx pasada al otro (la
/// firma no se toca). Escribe la sección `firmas` de `spec/vectors/sighash_ext.json`.
fn firma_cases() -> Vec<(String, Transaction, Vec<TxOut>, bool)> {
    let k = test_keys(0);
    let spent = vec![TxOut::pay(Amount(1_000_000), address(&k))];
    let base = |version: u32, extensions: Vec<Extension>| {
        let mut tx = Transaction {
            version,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: Hash48([0x51; 48]),
                    vout: 0,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(Amount(900_000), Hash48([0x52; 48]))],
            lock_time: 0,
            extensions,
        };
        sign_input(&mut tx, 0, &spent, &k).unwrap();
        tx
    };
    let mut out = Vec::new();
    let v1 = base(1, vec![]);
    out.push((
        "v1 firmada como v1".to_string(),
        v1.clone(),
        spent.clone(),
        true,
    ));
    let mut t = v1.clone();
    t.version = 2;
    out.push((
        "firma v1 presentada como v2 sin extensiones".into(),
        t,
        spent.clone(),
        false,
    ));
    let v2 = base(2, vec![]);
    out.push((
        "v2 sin extensiones firmada como v2".into(),
        v2.clone(),
        spent.clone(),
        true,
    ));
    let mut t = v2.clone();
    t.version = 1;
    out.push((
        "firma v2 presentada como v1".into(),
        t,
        spent.clone(),
        false,
    ));
    let v2e = base(2, vec![ext(1, 4)]);
    out.push((
        "v2 con extensión firmada como v2".into(),
        v2e.clone(),
        spent.clone(),
        true,
    ));
    let mut t = v2e.clone();
    t.extensions.clear();
    out.push((
        "firma v2 con la extensión quitada".into(),
        t,
        spent.clone(),
        false,
    ));
    let mut t = v2e.clone();
    t.version = 1;
    t.extensions.clear();
    out.push((
        "firma v2 con extensión presentada como v1".into(),
        t,
        spent.clone(),
        false,
    ));
    out
}

#[test]
fn una_firma_v1_no_vale_como_v2_ni_al_reves() {
    for (n, tx, spent, ok) in firma_cases() {
        assert_eq!(verify_all(&tx, &spent).is_ok(), ok, "{n}");
    }
}

/// `QTC_GENERAR=1 cargo test -p quantic-testkit --test extensiones genera -- --ignored`
#[test]
#[ignore = "generador de vectores"]
fn genera_vectores_sighash_ext() {
    use quantic_primitives::Encodable;
    if std::env::var("QTC_GENERAR").is_err() {
        return;
    }
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../spec/vectors/sighash_ext.json"
    );
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    v["firmas"] = firma_cases()
        .into_iter()
        .map(|(n, tx, spent, ok)| {
            serde_json::json!({
                "nombre": n,
                "tx": hex::encode(tx.to_bytes()),
                "gastadas": spent.iter().map(|o| hex::encode(o.to_bytes())).collect::<Vec<_>>(),
                "esperado": if ok { "ok" } else { "BadSignature" },
            })
        })
        .collect();
    std::fs::write(path, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
}
