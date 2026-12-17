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
            .keys(
                &quantic_wallet::WalletPath::receive(ChainParams::regtest().bip44_coin_type, 0, 0)
                    .unwrap(),
                ChainParams::regtest().recovery_params,
            )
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
        extensions: Vec::new(),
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
        extensions: Vec::new(),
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
        extensions: Vec::new(),
    };
    let mut mp = Mempool::new(10_000_000);
    let e = mp.accept(tx, &v, &ctx()).unwrap_err();
    assert_eq!(e, MempoolError::NonStandard("versión de hoja"));
    assert!(!e.is_consensus_invalid());
}

// ------------------------------------------- L2-4: padre por debajo de la base (TRUC 1+1)

const BASE: u64 = 10;

fn ctx_base(base: u64) -> AcceptCtx<'static> {
    AcceptCtx {
        base_fee: base,
        ..ctx()
    }
}

/// Padre de 1 entrada que no paga nada, y su vsize.
fn zero_parent(i: u8) -> (Transaction, u64) {
    let p = spend(&[(op(i), COIN)], 1, 0);
    let vs = p.vsize() as u64;
    (p, vs)
}

/// Hijo del padre `p` que paga `fee`.
fn child_of(p: &Transaction, fee: u64) -> Transaction {
    spend(&[out0(p)], 1, fee)
}

/// Tarifa de un hijo que paga su base, la del padre y `tip` por vbyte de los dos.
fn sponsor_fee(parent_vs: u64, tip: u64) -> u64 {
    (BASE + tip) * (parent_vs + VS + 10)
}

#[test]
fn padre_por_debajo_de_la_base_solo_no_entra() {
    let v = view(1);
    let (p, _) = zero_parent(0);
    let mut mp = Mempool::default();
    let e = mp.accept(p, &v, &ctx_base(BASE)).unwrap_err();
    assert_eq!(e, MempoolError::LowFee);
    assert!(
        !e.is_consensus_invalid(),
        "válida en consenso si otra tx la cubre"
    );
}

#[test]
fn padre_en_cero_con_hijo_que_paga_los_dos() {
    let v = view(1);
    let (p, pvs) = zero_parent(0);
    let c = child_of(&p, sponsor_fee(pvs, 2));
    let mut mp = Mempool::default();
    let (pid, cid) = mp
        .accept_package(p.clone(), c.clone(), &v, &ctx_base(BASE))
        .unwrap();
    let (pe, ce) = (mp.get(&pid).unwrap(), mp.get(&cid).unwrap());
    assert_eq!((pe.tip, pe.deficit), (0, BASE * pvs));
    assert_eq!(ce.sponsor_of, Some(pid));
    assert_eq!(ce.tip, ce.fee - BASE * ce.vsize - BASE * pvs);
    // Van juntos a la plantilla, padre primero.
    assert_eq!(mp.select(usize::MAX, BASE), vec![p.clone(), c.clone()]);
    // Si solo cabe el padre, no va ninguno.
    assert!(mp.select(pe.cost, BASE).is_empty());
    // Si la base sube y entre los dos ya no la pagan, tampoco.
    let total = pe.fee + ce.fee;
    let too_high = total / (pe.vsize + ce.vsize) + 1;
    assert!(mp.select(usize::MAX, too_high).is_empty());
    assert_eq!(
        mp.select(usize::MAX, total / (pe.vsize + ce.vsize)).len(),
        2
    );
}

#[test]
fn el_hijo_tiene_que_cubrir_al_padre_y_dejar_propina() {
    let v = view(1);
    let (p, pvs) = zero_parent(0);
    let mut mp = Mempool::default();
    // Paga su base y menos de lo que le falta al padre.
    let c = child_of(&p, BASE * (VS + 10) + BASE * pvs / 2);
    assert_eq!(
        mp.accept_package(p.clone(), c, &v, &ctx_base(BASE)),
        Err(MempoolError::LowFee)
    );
    // Cubre todo pero sin propina.
    let c = child_of(&p, sponsor_fee(pvs, 0));
    assert_eq!(
        mp.accept_package(p, c, &v, &ctx_base(BASE)),
        Err(MempoolError::LowTip)
    );
    assert!(mp.is_empty());
}

#[test]
fn reglas_truc_del_paquete() {
    let ctx = ctx_base(BASE);
    // Padre de más de 10 000 vbytes.
    let v = view(8);
    let ins: Vec<(OutPoint, u64)> = (0..6).map(|i| (op(i), COIN)).collect();
    let big = spend(&ins, 1, 0);
    assert!(big.vsize() as u64 > MAX_BELOW_BASE_PARENT_VSIZE);
    let c = child_of(&big, sponsor_fee(big.vsize() as u64, 2));
    let mut mp = Mempool::default();
    assert!(matches!(
        mp.accept_package(big, c, &v, &ctx),
        Err(MempoolError::Package(_))
    ));

    // Padre por debajo de la base con un padre sin confirmar.
    let v = view(3);
    let mut mp = Mempool::default();
    let g = spend(&[(op(0), COIN)], 1, fee(5) * BASE);
    mp.accept(g.clone(), &v, &ctx).unwrap();
    let p = spend(&[out0(&g)], 1, 0);
    let c = child_of(&p, sponsor_fee(p.vsize() as u64, 2));
    assert!(matches!(
        mp.accept_package(p, c, &v, &ctx),
        Err(MempoolError::Package(_))
    ));

    // Hijo con otro padre sin confirmar.
    let (p, pvs) = zero_parent(1);
    let other = spend(&[(op(2), COIN)], 1, fee(5) * BASE);
    mp.accept(other.clone(), &v, &ctx).unwrap();
    let c = spend(
        &[out0(&p), out0(&other)],
        1,
        sponsor_fee(pvs, 3) + BASE * VS,
    );
    assert!(matches!(
        mp.accept_package(p, c, &v, &ctx),
        Err(MempoolError::Package(_))
    ));
}

#[test]
fn un_solo_hijo_y_sin_nietos() {
    let ctx = ctx_base(BASE);
    let v = view(2);
    let p2 = spend(&[(op(0), COIN)], 2, 0);
    let pvs2 = p2.vsize() as u64;
    let c = spend(
        &[(
            OutPoint {
                txid: ids::txid(&p2),
                vout: 0,
            },
            p2.outputs[0].value.0,
        )],
        1,
        sponsor_fee(pvs2, 2),
    );
    let mut mp = Mempool::default();
    mp.accept_package(p2.clone(), c.clone(), &v, &ctx).unwrap();
    // Otro hijo por la otra salida del padre.
    let sib = spend(
        &[(
            OutPoint {
                txid: ids::txid(&p2),
                vout: 1,
            },
            p2.outputs[1].value.0,
        )],
        1,
        fee(50) * BASE,
    );
    assert_eq!(
        mp.accept(sib, &v, &ctx),
        Err(MempoolError::Package(
            "el padre por debajo de la base ya tiene hijo"
        ))
    );
    // Un nieto.
    let gc = spend(&[out0(&c)], 1, fee(50) * BASE);
    assert_eq!(
        mp.accept(gc, &v, &ctx),
        Err(MempoolError::Package(
            "el hijo de un padre por debajo de la base no puede tener hijos"
        ))
    );
    assert_eq!(mp.len(), 2);
}

#[test]
fn reemplazar_al_hijo_conserva_al_padre() {
    let ctx = ctx_base(BASE);
    let v = view(1);
    let (p, pvs) = zero_parent(0);
    let c1 = child_of(&p, sponsor_fee(pvs, 2));
    let mut mp = Mempool::default();
    let (pid, _) = mp.accept_package(p.clone(), c1.clone(), &v, &ctx).unwrap();
    // Un hijo nuevo que paga más reemplaza al anterior; el padre sigue.
    let c2 = child_of(&p, sponsor_fee(pvs, 10));
    let c2id = mp.accept(c2.clone(), &v, &ctx).unwrap();
    assert!(mp.get(&pid).is_some());
    assert_eq!(mp.get(&c2id).unwrap().sponsor_of, Some(pid));
    assert!(mp.get(&ids::txid(&c1)).is_none());
    assert_eq!(mp.select(usize::MAX, BASE), vec![p.clone(), c2.clone()]);
    // Un reemplazo que no cubre al padre no entra.
    let c3 = child_of(&p, BASE * (VS + 10) + 1);
    assert_eq!(mp.accept(c3, &v, &ctx), Err(MempoolError::LowFee));
    // Si el hijo sale, el padre sale con él.
    mp.remove(&c2id);
    assert!(mp.is_empty());
}

#[test]
fn padre_minado_solo_devuelve_la_propina_al_hijo() {
    let ctx = ctx_base(BASE);
    let v = view(1);
    let (p, pvs) = zero_parent(0);
    let c = child_of(&p, sponsor_fee(pvs, 2));
    let mut mp = Mempool::default();
    let (_, cid) = mp.accept_package(p.clone(), c.clone(), &v, &ctx).unwrap();
    let before = mp.get(&cid).unwrap().tip;
    // Un minero lo pagó de sus propinas: el padre se confirma sin el hijo.
    let b = Block {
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
        txs: vec![p.clone(), p.clone()],
    };
    mp.remove_for_block(&b, 1_000);
    let ce = mp.get(&cid).unwrap();
    assert_eq!(ce.sponsor_of, None);
    assert_eq!(ce.tip, before + BASE * pvs);
    assert_eq!(ce.tip, ce.fee - BASE * ce.vsize);
    assert_eq!(mp.select(usize::MAX, BASE), vec![c]);
}

/// El registro de aceptadas (para `txnotify`) está apagado por defecto; encendido, da cada
/// aceptada una vez y no las rechazadas.
#[test]
fn registro_de_aceptadas() {
    let v = view(3);
    let mut mp = Mempool::default();
    let a = spend(&[(op(0), COIN)], 1, fee(2));
    let ida = mp.accept(a, &v, &ctx()).unwrap();
    assert!(mp.take_accepted().is_empty(), "apagado no registra");
    mp.log_accepted(true);
    let b = spend(&[(op(1), COIN)], 1, fee(2));
    let idb = mp.accept(b, &v, &ctx()).unwrap();
    let low = spend(&[(op(2), COIN)], 1, VS / 2);
    assert!(mp.accept(low, &v, &ctx()).is_err());
    assert_eq!(mp.take_accepted(), vec![idb]);
    assert!(mp.take_accepted().is_empty());
    assert_ne!(ida, idb);
    mp.log_accepted(false);
    let c = spend(&[(op(2), COIN)], 1, fee(2));
    mp.accept(c, &v, &ctx()).unwrap();
    assert!(mp.take_accepted().is_empty());
}
