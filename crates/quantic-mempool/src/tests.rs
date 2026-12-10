//! Pruebas de la mempool con transacciones híbridas firmadas de verdad.
use std::{collections::HashMap, sync::OnceLock};

use quantic_consensus::{ChainParams, validation::Coin};
use quantic_primitives::{TxIn, Witness};
use quantic_wallet::{
    AccountKeys, Wallet,
    builder::{commitment, sign_input},
};

use super::*;

const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
const COIN: u64 = 100_000_000;
/// vsize aproximado de una tx híbrida 1→1 (medido: 1.965).
const VS: u64 = 1_965;

fn keys() -> &'static AccountKeys {
    static K: OnceLock<AccountKeys> = OnceLock::new();
    K.get_or_init(|| {
        Wallet::from_mnemonic(MNEMONIC, "")
            .unwrap()
            .keys(0, 0, ChainParams::regtest().recovery_params)
            .unwrap()
    })
}

#[derive(Default)]
struct View(HashMap<OutPoint, Coin>);

impl UtxoView for View {
    fn coin(&self, op: &OutPoint) -> Option<Coin> {
        self.0.get(op).cloned()
    }
}

fn ctx() -> AcceptCtx<'static> {
    AcceptCtx {
        base_fee: 1,
        next_height: 1_000,
        coinbase_maturity: 100,
        tip: Hash48::ZERO,
        median_time_past: 0,
        mtp: None,
    }
}

/// Vista con `n` monedas confirmadas de 1 QTIC.
fn view(n: u8) -> View {
    let mut v = View::default();
    for i in 0..n {
        v.0.insert(
            OutPoint {
                txid: Hash48([i + 1; 48]),
                vout: 0,
            },
            Coin {
                out: TxOut::pay(Amount(COIN), commitment(keys())),
                height: 1,
                coinbase: false,
            },
        );
    }
    v
}

fn op(i: u8) -> OutPoint {
    OutPoint {
        txid: Hash48([i + 1; 48]),
        vout: 0,
    }
}

/// Gasta `inputs` (con sus valores) en `outs` salidas iguales, dejando `fee` de tarifa.
fn spend(inputs: &[(OutPoint, u64)], outs: usize, fee: u64) -> Transaction {
    let total: u64 = inputs.iter().map(|x| x.1).sum();
    let each = (total - fee) / outs as u64;
    let rest = total - fee - each * outs as u64;
    let to = commitment(keys());
    let mut tx = Transaction {
        version: 1,
        inputs: inputs
            .iter()
            .map(|(o, _)| TxIn {
                prevout: *o,
                sequence: u32::MAX,
                witness: Witness::default(),
            })
            .collect(),
        outputs: (0..outs)
            .map(|i| TxOut::pay(Amount(each + if i == 0 { rest } else { 0 }), to))
            .collect(),
        lock_time: 0,
    };
    let spent: Vec<TxOut> = inputs
        .iter()
        .map(|(_, v)| TxOut::pay(Amount(*v), to))
        .collect();
    for i in 0..inputs.len() {
        sign_input(&mut tx, i, &spent, keys()).unwrap();
    }
    tx
}

fn out0(tx: &Transaction) -> (OutPoint, u64) {
    (
        OutPoint {
            txid: ids::txid(tx),
            vout: 0,
        },
        tx.outputs[0].value.0,
    )
}

/// Tarifa para `tip` quanta/vB de propina sobre una base de 1.
fn fee(tip: u64) -> u64 {
    VS * (1 + tip) + 200
}

#[test]
fn acepta_y_rechaza_por_tarifa() {
    let v = view(2);
    let mut mp = Mempool::default();
    let low = spend(&[(op(0), COIN)], 1, VS / 2);
    assert_eq!(mp.accept(low, &v, &ctx()), Err(MempoolError::LowFee));
    let no_tip = spend(&[(op(0), COIN)], 1, VS);
    assert_eq!(mp.accept(no_tip, &v, &ctx()), Err(MempoolError::LowTip));
    let ok = spend(&[(op(0), COIN)], 1, fee(2));
    mp.accept(ok, &v, &ctx()).unwrap();
    assert_eq!(mp.len(), 1);
}

#[test]
fn entradas_repetidas_son_invalidas_por_consenso() {
    let v = view(1);
    let mut mp = Mempool::default();
    let tx = spend(&[(op(0), COIN), (op(0), COIN)], 1, fee(2));
    let e = mp.accept(tx, &v, &ctx()).unwrap_err();
    assert!(e.is_consensus_invalid(), "{e:?}");
}

#[test]
fn coinbase_inmadura_no_entra() {
    let mut v = view(1);
    v.0.get_mut(&op(0)).unwrap().coinbase = true;
    v.0.get_mut(&op(0)).unwrap().height = 950;
    let mut mp = Mempool::default();
    let tx = spend(&[(op(0), COIN)], 1, fee(2));
    let e = mp.accept(tx, &v, &ctx()).unwrap_err();
    assert_eq!(e, MempoolError::Immature);
    assert!(!e.is_consensus_invalid());
}

#[test]
fn cadena_sin_confirmar_y_tope_de_25_ancestros() {
    let v = view(1);
    let mut mp = Mempool::default();
    let mut prev = (op(0), COIN);
    for i in 0..MAX_ANCESTORS {
        let tx = spend(&[prev], 1, fee(2));
        prev = out0(&tx);
        let id = mp.accept(tx, &v, &ctx()).unwrap();
        assert_eq!(mp.get(&id).unwrap().ancestor_count(), i + 1);
    }
    let tx = spend(&[prev], 1, fee(2));
    assert_eq!(
        mp.accept(tx, &v, &ctx()),
        Err(MempoolError::TooLong("ancestros"))
    );
}

#[test]
fn rbf_reglas() {
    let v = view(2);
    let mut mp = Mempool::default();
    let a = spend(&[(op(0), COIN)], 1, fee(5));
    let a_id = mp.accept(a.clone(), &v, &ctx()).unwrap();
    // Mismo tamaño, propina total apenas mayor pero sin cubrir MIN_RELAY_TIP · vsize.
    let b = spend(&[(op(0), COIN)], 1, fee(5) + 10);
    assert_eq!(
        mp.accept(b, &v, &ctx()),
        Err(MempoolError::Replacement("propina total insuficiente"))
    );
    // Propina total suficiente pero tasa no mayor: más grande (2 salidas) con la misma tasa.
    let c = spend(&[(op(0), COIN)], 40, fee(5) + VS);
    assert!(matches!(
        mp.accept(c, &v, &ctx()),
        Err(MempoolError::Replacement(_))
    ));
    // Entrada sin confirmar nueva: gasta además un hijo de otra tx de la mempool.
    let other = spend(&[(op(1), COIN)], 1, fee(5));
    mp.accept(other.clone(), &v, &ctx()).unwrap();
    let d = spend(&[(op(0), COIN), out0(&other)], 1, fee(50));
    assert_eq!(
        mp.accept(d, &v, &ctx()),
        Err(MempoolError::Replacement("entrada sin confirmar nueva"))
    );
    // Válido: paga más que todo lo que desaloja (a y su hijo) + 1/vB.
    let child = spend(&[out0(&a)], 1, fee(5));
    let child_id = mp.accept(child, &v, &ctx()).unwrap();
    let r = spend(&[(op(0), COIN)], 1, fee(20));
    let r_id = mp.accept(r, &v, &ctx()).unwrap();
    assert!(mp.get(&a_id).is_none() && mp.get(&child_id).is_none());
    assert!(mp.get(&r_id).is_some());
}

/// `n` tx que gastan `coin` en 30 salidas, más 24 hijas: 25 tx por moneda.
fn family(mp: &mut Mempool, v: &View, coin: OutPoint) -> usize {
    let a = spend(&[(coin, COIN)], 30, fee(5));
    mp.accept(a.clone(), v, &ctx()).unwrap();
    let a_id = ids::txid(&a);
    let mut n = 1;
    for vout in 0..30u32 {
        let o = OutPoint { txid: a_id, vout };
        let val = a.outputs[vout as usize].value.0;
        if mp.accept(spend(&[(o, val)], 1, fee(5)), v, &ctx()).is_ok() {
            n += 1;
        }
    }
    n
}

#[test]
fn tope_de_25_descendientes() {
    let v = view(1);
    let mut mp = Mempool::default();
    assert_eq!(family(&mut mp, &v, op(0)), MAX_DESCENDANTS);
    let a_id = mp
        .entries
        .values()
        .find(|e| e.tx.inputs[0].prevout == op(0))
        .map(|e| ids::txid(&e.tx))
        .unwrap();
    assert_eq!(mp.get(&a_id).unwrap().descendant_count(), MAX_DESCENDANTS);
}

#[test]
fn rbf_no_desaloja_mas_de_100() {
    let v = view(5);
    let mut mp = Mempool::default();
    for i in 0..5 {
        family(&mut mp, &v, op(i));
    }
    assert_eq!(mp.len(), 125);
    let coins: Vec<(OutPoint, u64)> = (0..5).map(|i| (op(i), COIN)).collect();
    let r = spend(&coins, 1, COIN);
    assert_eq!(
        mp.accept(r, &v, &ctx()),
        Err(MempoolError::Replacement("desaloja más de 100"))
    );
    assert_eq!(mp.len(), 125);
}

#[test]
fn cpfp_paquete_y_seleccion() {
    let v = view(2);
    let mut mp = Mempool::default();
    // Padre sin propina: solo no entra.
    let parent = spend(&[(op(0), COIN)], 1, VS + 100);
    assert_eq!(
        mp.accept(parent.clone(), &v, &ctx()),
        Err(MempoolError::LowTip)
    );
    // Con un hijo de propina alta, entran juntos.
    let child = spend(&[out0(&parent)], 1, fee(50));
    let (pid, cid) = mp
        .accept_package(parent.clone(), child.clone(), &v, &ctx())
        .unwrap();
    // Otra tx con propina 10: queda detrás del paquete (~25/vB en conjunto).
    let mid = spend(&[(op(1), COIN)], 1, fee(10));
    let mid_id = mp.accept(mid, &v, &ctx()).unwrap();
    let sel: Vec<Hash48> = mp.select(1_000_000, 1).iter().map(ids::txid).collect();
    assert_eq!(sel, vec![pid, cid, mid_id], "el padre va antes que el hijo");
    // Con lugar para una sola tx, entra la del medio (el paquete no cabe entero).
    let one = mp.get(&mid_id).unwrap().size;
    let sel: Vec<Hash48> = mp.select(one + 10, 1).iter().map(ids::txid).collect();
    assert_eq!(sel, vec![mid_id]);
}

#[test]
fn paquete_mal_armado() {
    let v = view(2);
    let mut mp = Mempool::default();
    let parent = spend(&[(op(0), COIN)], 1, VS + 100);
    let unrelated = spend(&[(op(1), COIN)], 1, fee(50));
    assert_eq!(
        mp.accept_package(parent.clone(), unrelated, &v, &ctx()),
        Err(MempoolError::Package("el hijo no gasta al padre"))
    );
    let child = spend(&[out0(&parent)], 1, VS + 200);
    assert_eq!(
        mp.accept_package(parent, child, &v, &ctx()),
        Err(MempoolError::LowTip)
    );
    assert!(mp.is_empty());
}

#[test]
fn base_que_sube_deja_afuera_al_hijo() {
    let v = view(1);
    let mut mp = Mempool::default();
    let p = spend(&[(op(0), COIN)], 1, fee(1));
    mp.accept(p.clone(), &v, &ctx()).unwrap();
    let c = spend(&[out0(&p)], 1, fee(100));
    mp.accept(c, &v, &ctx()).unwrap();
    // Base 3: el padre (propina 1, total 2/vB) ya no la paga, y el hijo sin él tampoco va.
    assert!(mp.select(1_000_000, 3).is_empty());
}

#[test]
fn llena_desaloja_por_paquete_y_sube_la_minima() {
    let v = view(4);
    let probe = spend(&[(op(0), COIN)], 1, fee(2));
    let size = probe.to_bytes().len();
    let mut mp = Mempool::new(size * 2 + size / 2);
    let cheap = mp.accept(probe, &v, &ctx()).unwrap();
    let mid = mp
        .accept(spend(&[(op(1), COIN)], 1, fee(5)), &v, &ctx())
        .unwrap();
    let rich = mp
        .accept(spend(&[(op(2), COIN)], 1, fee(9)), &v, &ctx())
        .unwrap();
    assert!(mp.get(&cheap).is_none(), "sale la de menor propina");
    assert!(mp.get(&mid).is_some() && mp.get(&rich).is_some());
    assert!(mp.min_tip_rate() >= 3, "mínima {}", mp.min_tip_rate());
    // Una más barata que lo expulsado + 1 ya no entra.
    assert_eq!(
        mp.accept(spend(&[(op(3), COIN)], 1, fee(2)), &v, &ctx()),
        Err(MempoolError::LowTip)
    );
}

#[test]
fn bloque_saca_minadas_y_conflictos_y_alimenta_al_estimador() {
    let v = view(2);
    let mut mp = Mempool::default();
    let a = spend(&[(op(0), COIN)], 1, fee(5));
    let b = spend(&[(op(1), COIN)], 1, fee(5));
    mp.accept(a.clone(), &v, &ctx()).unwrap();
    mp.accept(b, &v, &ctx()).unwrap();
    // El bloque mina `a` y otra tx que gasta lo mismo que `b`.
    let b2 = spend(&[(op(1), COIN)], 2, fee(5));
    let cb = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint::NULL,
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(1), Hash48::ZERO)],
        lock_time: 1_000,
    };
    let blk = Block {
        header: quantic_primitives::BlockHeader {
            version: 1,
            prev_block: Hash48::ZERO,
            merkle_root: Hash48::ZERO,
            witness_root: Hash48::ZERO,
            time: 0,
            bits: 0,
            nonce: 0,
        },
        aux_pow: None,
        txs: vec![cb, a, b2],
    };
    mp.remove_for_block(&blk, 1_000);
    assert!(mp.is_empty());
    assert_eq!(mp.estimator().height(), 1_000);
}

/// L2-2: una hoja de versión desconocida es válida en consenso (soft fork futuro). La mempool
/// no la acepta, pero tampoco la trata como inválida: el par que la manda no se castiga.
#[test]
fn hoja_desconocida_no_estandar_y_sin_castigo() {
    use quantic_script::Leaf;
    let u = Leaf::Unknown {
        version: 0x42,
        data: vec![1, 2, 3],
    };
    let mut v = View::default();
    v.0.insert(
        op(0),
        Coin {
            out: TxOut::pay(Amount(COIN), u.hash()),
            height: 1,
            coinbase: false,
        },
    );
    let tx = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: op(0),
            sequence: u32::MAX,
            witness: Witness(vec![u.encode(), vec![], vec![9; 5], vec![]]),
        }],
        outputs: vec![TxOut::pay(Amount(COIN - 100_000), commitment(keys()))],
        lock_time: 0,
    };
    let mut mp = Mempool::new(10_000_000);
    let e = mp.accept(tx, &v, &ctx()).unwrap_err();
    assert_eq!(e, MempoolError::NonStandard("versión de hoja"));
    assert!(!e.is_consensus_invalid());
}
