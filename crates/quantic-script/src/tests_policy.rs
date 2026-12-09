//! Pruebas de la hoja de política (0x03): codificación, forma del testigo, hashlock, bloqueos y
//! firmas k-de-n.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use quantic_crypto::{hash, hybrid, mldsa, schnorr};
use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};

use crate::{
    leaf::{HashKind, Leaf, POLICY_MAX_K, PolicyLeaf, branch, policy_key_hash, single_commitment},
    sighash::sighash,
    verify::{POLICY_SIG_ITEM_LEN, ScriptError, ScriptFlags, verify_input},
};

fn key(i: u8) -> hybrid::SecretKey {
    hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[i.wrapping_add(1); 32]).unwrap(),
        mldsa: mldsa::SecretKey::from_seed(&[i.wrapping_add(100); 32]),
    }
}

fn keys(n: u8) -> Vec<hybrid::SecretKey> {
    (0..n).map(key).collect()
}

fn leaf(k: u8, ks: &[hybrid::SecretKey]) -> PolicyLeaf {
    PolicyLeaf {
        k,
        keys: ks.iter().map(|s| policy_key_hash(&s.public())).collect(),
        after: None,
        older: None,
        hashlock: None,
    }
}

const PRE: [u8; 32] = [0x5a; 32];

/// Tx de 1 entrada que gasta una salida con `commitment`.
fn tx_for(commitment: Hash48, lock_time: u32, sequence: u32) -> (Transaction, Vec<TxOut>) {
    let tx = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint {
                txid: Hash48([1; 48]),
                vout: 0,
            },
            sequence,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(40_000), Hash48([2; 48]))],
        lock_time,
        extensions: Vec::new(),
    };
    (tx, vec![TxOut::pay(Amount(50_000), commitment)])
}

fn part(tx: &Transaction, spent: &[TxOut], p: &PolicyLeaf, k: &hybrid::SecretKey) -> Vec<u8> {
    let msg = sighash(tx, 0, spent, &Leaf::Policy(p.clone()).hash());
    let sig = k.sign(&msg.0).unwrap();
    let pk = k.public();
    [&pk.schnorr[..], &pk.mldsa, &sig.schnorr, &sig.mldsa].concat()
}

/// Testigo con las firmas de `signers` (índices en la hoja), hoja sola en el compromiso.
fn witness(
    tx: &Transaction,
    spent: &[TxOut],
    p: &PolicyLeaf,
    ks: &[hybrid::SecretKey],
    signers: &[usize],
    pre: &[u8],
) -> Witness {
    let sel: u16 = signers.iter().fold(0, |s, i| s | (1 << i));
    let mut items = vec![
        Leaf::Policy(p.clone()).encode(),
        vec![],
        pre.to_vec(),
        sel.to_le_bytes().to_vec(),
    ];
    items.extend(signers.iter().map(|&i| part(tx, spent, p, &ks[i])));
    Witness(items)
}

fn run(
    p: &PolicyLeaf,
    lock_time: u32,
    sequence: u32,
    f: impl FnOnce(&mut Vec<Vec<u8>>, &Transaction, &[TxOut]),
) -> Result<(), ScriptError> {
    let (mut tx, spent) = tx_for(
        single_commitment(&Leaf::Policy(p.clone())),
        lock_time,
        sequence,
    );
    let mut items = Vec::new();
    f(&mut items, &tx, &spent);
    tx.inputs[0].witness = Witness(items);
    let r = verify_input(&tx, 0, &spent, ScriptFlags::default());
    // La política no cambia nada en una hoja conocida.
    let pol = ScriptFlags {
        recovery_active: false,
        discourage_unknown_leaf: true,
    };
    assert_eq!(r, verify_input(&tx, 0, &spent, pol));
    r
}

/// Gasto con `signers` y la preimagen `pre`.
fn spend(
    p: &PolicyLeaf,
    ks: &[hybrid::SecretKey],
    signers: &[usize],
    pre: &[u8],
    lock_time: u32,
    sequence: u32,
) -> Result<(), ScriptError> {
    run(p, lock_time, sequence, |items, tx, spent| {
        *items = witness(tx, spent, p, ks, signers, pre).0;
    })
}

// ------------------------------------------------------------ codificación

#[test]
fn ida_y_vuelta_con_todas_las_banderas() {
    let ks = keys(3);
    for flags in 0u8..8 {
        let mut p = leaf(2, &ks);
        if flags & 1 != 0 {
            p.after = Some(700_000);
        }
        if flags & 2 != 0 {
            p.older = Some((1 << 22) | 144);
        }
        if flags & 4 != 0 {
            p.hashlock = Some((HashKind::Sha256, [9; 32]));
        }
        let l = Leaf::Policy(p.clone());
        let e = l.encode();
        assert_eq!(e[1], flags);
        assert_eq!(
            e.len(),
            4 + 3 * 48
                + 4 * usize::from(flags & 1)
                + 4 * usize::from((flags >> 1) & 1)
                + 33 * usize::from(flags >> 2)
        );
        assert_eq!(Leaf::decode(&e), Some(l));
        assert!(Leaf::Policy(p).needs_commit_reveal());
    }
}

#[test]
fn codificaciones_invalidas() {
    let ks = keys(3);
    let good = Leaf::Policy(leaf(2, &ks)).encode();
    let with = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut e = good.clone();
        f(&mut e);
        Leaf::decode(&e)
    };
    assert!(with(&|_| {}).is_some());
    assert_eq!(with(&|e| e.push(0)), None, "un byte de más");
    assert_eq!(
        with(&|e| {
            e.pop();
        }),
        None,
        "un byte de menos"
    );
    for bit in 3..8 {
        assert_eq!(
            with(&|e| e[1] |= 1 << bit),
            None,
            "bandera desconocida {bit}"
        );
    }
    assert_eq!(with(&|e| e[1] = 0x01), None, "after anunciado y ausente");
    assert_eq!(with(&|e| e[2] = 0), None, "k = 0");
    assert_eq!(with(&|e| e[2] = 4), None, "k > n");
    assert_eq!(Leaf::decode(&[0x03, 0, 0, 0]), None, "n = 0");
    assert_eq!(Leaf::decode(&[0x03, 0, 1]), None, "sin n");
    assert_eq!(Leaf::decode(&[0x03]), None, "sin nada");
    assert_eq!(
        with(&|e| {
            let k1 = e[4..52].to_vec();
            e[52..100].copy_from_slice(&k1);
        }),
        None,
        "llaves repetidas"
    );
    // n = 17 y k = 13.
    let many: Vec<Hash48> = (0..17u8).map(|i| Hash48([i; 48])).collect();
    let p17 = PolicyLeaf {
        k: 1,
        keys: many.clone(),
        after: None,
        older: None,
        hashlock: None,
    };
    assert!(!p17.is_valid());
    assert_eq!(Leaf::decode(&p17.encode()), None);
    let p16 = PolicyLeaf {
        keys: many[..16].to_vec(),
        ..p17.clone()
    };
    assert!(Leaf::decode(&p16.encode()).is_some());
    let k13 = PolicyLeaf {
        k: 13,
        keys: many[..13].to_vec(),
        ..p17.clone()
    };
    assert_eq!(Leaf::decode(&k13.encode()), None, "k = 13 > 12");
    let k12 = PolicyLeaf {
        k: 12,
        keys: many[..13].to_vec(),
        ..p17
    };
    assert!(Leaf::decode(&k12.encode()).is_some());
    // `older` con bits fuera de 22 y 0–15, o con el bit 31.
    for bad in [1u32 << 31, 1 << 16, 1 << 21, 1 << 23, 1 << 30] {
        let p = PolicyLeaf {
            older: Some(bad | 10),
            ..leaf(1, &ks)
        };
        assert_eq!(Leaf::decode(&p.encode()), None, "older {bad:#x}");
    }
    let p = PolicyLeaf {
        older: Some((1 << 22) | 0xFFFF),
        ..leaf(1, &ks)
    };
    assert!(Leaf::decode(&p.encode()).is_some());
    // `hash_kind` desconocido.
    for kind in [0u8, 3, 0xFF] {
        let mut e = Leaf::Policy(PolicyLeaf {
            hashlock: Some((HashKind::Sha3_256, [1; 32])),
            ..leaf(1, &ks)
        })
        .encode();
        let at = e.len() - 33;
        e[at] = kind;
        assert_eq!(Leaf::decode(&e), None, "hash_kind {kind}");
    }
}

#[test]
fn hash_de_llave_con_etiqueta_qtc() {
    let pk = key(0).public();
    let mut h = sha3::Sha3_384::default();
    use sha3::Digest;
    h.update([17u8]);
    h.update(b"QTC-POLICY-KEY-v1");
    h.update(pk.schnorr);
    h.update(&pk.mldsa);
    assert_eq!(policy_key_hash(&pk).0[..], h.finalize()[..]);
}

// ------------------------------------------------------------ multifirma

#[test]
fn dos_de_dos() {
    let ks = keys(2);
    let p = leaf(2, &ks);
    assert_eq!(spend(&p, &ks, &[0, 1], &[], 0, u32::MAX), Ok(()));
}

#[test]
fn dos_de_tres_cada_combinacion() {
    let ks = keys(3);
    let p = leaf(2, &ks);
    for s in [[0, 1], [0, 2], [1, 2]] {
        assert_eq!(spend(&p, &ks, &s, &[], 0, u32::MAX), Ok(()), "{s:?}");
    }
}

#[test]
fn once_de_quince() {
    let ks = keys(15);
    let p = leaf(11, &ks);
    let s: Vec<usize> = (2..13).collect();
    assert_eq!(spend(&p, &ks, &s, &[], 0, u32::MAX), Ok(()));
}

#[test]
fn doce_de_doce_llena_el_testigo() {
    let ks = keys(12);
    let p = leaf(POLICY_MAX_K as u8, &ks);
    let s: Vec<usize> = (0..12).collect();
    assert_eq!(spend(&p, &ks, &s, &[], 0, u32::MAX), Ok(()));
}

#[test]
fn una_llave_equivocada_invalida() {
    let ks = keys(3);
    let p = leaf(2, &ks);
    // Firmas válidas, pero la del índice 1 viene de una llave que no está en la hoja.
    let r = run(&p, 0, u32::MAX, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
        items[5] = part(tx, spent, &p, &key(77));
    });
    assert_eq!(r, Err(ScriptError::BadSignature));
    // Las llaves correctas en el orden equivocado del selector, también.
    let r = run(&p, 0, u32::MAX, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0, 2], &[]).0;
        items.swap(4, 5);
    });
    assert_eq!(r, Err(ScriptError::BadSignature));
}

#[test]
fn una_firma_mala_invalida() {
    let ks = keys(2);
    let p = leaf(2, &ks);
    let r = run(&p, 0, u32::MAX, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
        let last = items[5].len() - 1;
        items[5][last] ^= 1;
    });
    assert_eq!(r, Err(ScriptError::BadSignature));
}

#[test]
fn selector_con_bits_de_mas_o_de_menos() {
    let ks = keys(3);
    let p = leaf(2, &ks);
    for sel in [0b001u16, 0b111, 0b1001, 1 << 15, 0, 0b11 << 3] {
        let r = run(&p, 0, u32::MAX, |items, tx, spent| {
            *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
            items[3] = sel.to_le_bytes().to_vec();
        });
        assert_eq!(r, Err(ScriptError::BadWitness), "selector {sel:#b}");
    }
    for bad in [vec![3u8], vec![3, 0, 0], vec![]] {
        let r = run(&p, 0, u32::MAX, |items, tx, spent| {
            *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
            items[3] = bad.clone();
        });
        assert_eq!(
            r,
            Err(ScriptError::BadWitness),
            "selector de {} B",
            bad.len()
        );
    }
}

#[test]
fn elementos_de_mas_o_de_menos() {
    let ks = keys(2);
    let p = leaf(2, &ks);
    let r = run(&p, 0, u32::MAX, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
        let extra = items[5].clone();
        items.push(extra);
    });
    assert_eq!(r, Err(ScriptError::BadWitness), "4 + k + 1");
    let r = run(&p, 0, u32::MAX, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
        items.pop();
    });
    assert_eq!(r, Err(ScriptError::BadWitness), "4 + k − 1");
    for n in 1..4 {
        let r = run(&p, 0, u32::MAX, |items, tx, spent| {
            *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
            items.truncate(n);
        });
        assert_eq!(r, Err(ScriptError::BadWitness), "{n} elementos");
    }
    // Firma de largo distinto.
    let r = run(&p, 0, u32::MAX, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0, 1], &[]).0;
        items[4].push(0);
    });
    assert_eq!(r, Err(ScriptError::BadWitness));
    assert_eq!(POLICY_SIG_ITEM_LEN, 32 + 2592 + 64 + 4627);
}

#[test]
fn firma_de_otra_hoja_no_sirve() {
    // La misma llave en dos hojas distintas del mismo árbol: el sighash incluye el hash de la
    // hoja, así que la firma de una no vale en la otra.
    let ks = keys(2);
    let a = leaf(1, &ks[..1]);
    let b = PolicyLeaf {
        after: Some(10),
        ..leaf(1, &ks[..1])
    };
    let (la, lb) = (Leaf::Policy(a.clone()), Leaf::Policy(b.clone()));
    let root = branch(&la.hash(), &lb.hash());
    let (mut tx, spent) = tx_for(root, 10, 0);
    let sig_a = part(&tx, &spent, &a, &ks[0]);
    tx.inputs[0].witness = Witness(vec![
        lb.encode(),
        la.hash().0.to_vec(),
        vec![],
        1u16.to_le_bytes().to_vec(),
        sig_a.clone(),
    ]);
    assert_eq!(
        verify_input(&tx, 0, &spent, ScriptFlags::default()),
        Err(ScriptError::BadSignature)
    );
    tx.inputs[0].witness = Witness(vec![
        la.encode(),
        lb.hash().0.to_vec(),
        vec![],
        1u16.to_le_bytes().to_vec(),
        sig_a,
    ]);
    assert_eq!(verify_input(&tx, 0, &spent, ScriptFlags::default()), Ok(()));
}

#[test]
fn compromiso_equivocado() {
    let ks = keys(1);
    let p = leaf(1, &ks);
    let (mut tx, spent) = tx_for(Hash48([7; 48]), 0, u32::MAX);
    tx.inputs[0].witness = witness(&tx, &spent, &p, &ks, &[0], &[]);
    assert_eq!(
        verify_input(&tx, 0, &spent, ScriptFlags::default()),
        Err(ScriptError::CommitmentMismatch)
    );
}

// ------------------------------------------------------------ hashlock

#[test]
fn hashlock_sha3_y_sha256() {
    let ks = keys(1);
    for kind in [HashKind::Sha3_256, HashKind::Sha256] {
        let p = PolicyLeaf {
            hashlock: Some((kind, kind.digest(&PRE))),
            ..leaf(1, &ks)
        };
        assert_eq!(spend(&p, &ks, &[0], &PRE, 0, u32::MAX), Ok(()), "{kind:?}");
        assert_eq!(
            spend(&p, &ks, &[0], &[0x5b; 32], 0, u32::MAX),
            Err(ScriptError::BadPreimage)
        );
        assert_eq!(
            spend(&p, &ks, &[0], &PRE[..31], 0, u32::MAX),
            Err(ScriptError::BadWitness),
            "31 B"
        );
        assert_eq!(
            spend(&p, &ks, &[0], &[PRE.as_slice(), &[0]].concat(), 0, u32::MAX),
            Err(ScriptError::BadWitness),
            "33 B"
        );
        assert_eq!(
            spend(&p, &ks, &[0], &[], 0, u32::MAX),
            Err(ScriptError::BadWitness),
            "vacía"
        );
    }
    assert_eq!(HashKind::Sha256.digest(&PRE), hash::sha256(&PRE));
    // SHA-256 simple, no doble (el de un HTLC de Bitcoin con OP_SHA256).
    assert_ne!(HashKind::Sha256.digest(&PRE), hash::sha256d(&PRE).0);
}

#[test]
fn sin_hashlock_la_preimagen_va_vacia() {
    let ks = keys(1);
    let p = leaf(1, &ks);
    assert_eq!(spend(&p, &ks, &[0], &[], 0, u32::MAX), Ok(()));
    assert_eq!(
        spend(&p, &ks, &[0], &PRE, 0, u32::MAX),
        Err(ScriptError::BadWitness)
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[0], 0, u32::MAX),
        Err(ScriptError::BadWitness)
    );
}

// ------------------------------------------------------------ bloqueos

#[test]
fn after_por_altura() {
    let ks = keys(1);
    let p = PolicyLeaf {
        after: Some(1_000),
        ..leaf(1, &ks)
    };
    assert_eq!(spend(&p, &ks, &[0], &[], 1_000, 0), Ok(()));
    assert_eq!(spend(&p, &ks, &[0], &[], 1_001, 0xFFFF_FFFE), Ok(()));
    assert_eq!(
        spend(&p, &ks, &[0], &[], 999, 0),
        Err(ScriptError::LockNotMet),
        "−1 bloque"
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[], 1_000, u32::MAX),
        Err(ScriptError::LockNotMet),
        "sequence final"
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[], 500_000_000, 0),
        Err(ScriptError::LockNotMet),
        "lock_time de tiempo"
    );
}

#[test]
fn after_por_tiempo() {
    let ks = keys(1);
    let t = 1_800_000_000;
    let p = PolicyLeaf {
        after: Some(t),
        ..leaf(1, &ks)
    };
    assert_eq!(spend(&p, &ks, &[0], &[], t, 0), Ok(()));
    assert_eq!(
        spend(&p, &ks, &[0], &[], t - 1, 0),
        Err(ScriptError::LockNotMet),
        "−1 s"
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[], 499_999_999, 0),
        Err(ScriptError::LockNotMet),
        "lock_time de altura"
    );
    // Fronteras del umbral.
    let p = PolicyLeaf {
        after: Some(499_999_999),
        ..leaf(1, &ks)
    };
    assert_eq!(spend(&p, &ks, &[0], &[], 499_999_999, 0), Ok(()));
    assert_eq!(
        spend(&p, &ks, &[0], &[], 500_000_000, 0),
        Err(ScriptError::LockNotMet)
    );
    let p = PolicyLeaf {
        after: Some(500_000_000),
        ..leaf(1, &ks)
    };
    assert_eq!(spend(&p, &ks, &[0], &[], 500_000_000, 0), Ok(()));
}

#[test]
fn older_por_bloques_y_por_tiempo() {
    let ks = keys(1);
    let p = PolicyLeaf {
        older: Some(144),
        ..leaf(1, &ks)
    };
    assert_eq!(spend(&p, &ks, &[0], &[], 0, 144), Ok(()));
    assert_eq!(spend(&p, &ks, &[0], &[], 0, 145), Ok(()));
    assert_eq!(
        spend(&p, &ks, &[0], &[], 0, 143),
        Err(ScriptError::LockNotMet),
        "−1 bloque"
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[], 0, (1 << 22) | 144),
        Err(ScriptError::LockNotMet),
        "tipo mezclado"
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[], 0, (1 << 31) | 144),
        Err(ScriptError::LockNotMet),
        "bit 31"
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[], 0, u32::MAX),
        Err(ScriptError::LockNotMet),
        "final"
    );
    // Bits de `sequence` fuera de 31, 22 y 0–15 no cuentan (BIP-68 los ignora).
    assert_eq!(spend(&p, &ks, &[0], &[], 0, (1 << 20) | 144), Ok(()));
    // Por tiempo: unidades de 512 s.
    let p = PolicyLeaf {
        older: Some((1 << 22) | 10),
        ..leaf(1, &ks)
    };
    assert_eq!(spend(&p, &ks, &[0], &[], 0, (1 << 22) | 10), Ok(()));
    assert_eq!(
        spend(&p, &ks, &[0], &[], 0, (1 << 22) | 9),
        Err(ScriptError::LockNotMet),
        "−512 s"
    );
    assert_eq!(
        spend(&p, &ks, &[0], &[], 0, 10),
        Err(ScriptError::LockNotMet),
        "tipo mezclado"
    );
}

#[test]
fn todas_las_condiciones_a_la_vez() {
    let ks = keys(3);
    let p = PolicyLeaf {
        after: Some(50),
        older: Some(6),
        hashlock: Some((HashKind::Sha3_256, hash::sha3_256(&PRE))),
        ..leaf(2, &ks)
    };
    assert_eq!(spend(&p, &ks, &[0, 2], &PRE, 50, 6), Ok(()));
    assert_eq!(
        spend(&p, &ks, &[0, 2], &PRE, 49, 6),
        Err(ScriptError::LockNotMet)
    );
    assert_eq!(
        spend(&p, &ks, &[0, 2], &PRE, 50, 5),
        Err(ScriptError::LockNotMet)
    );
    assert_eq!(
        spend(&p, &ks, &[0, 2], &[1; 32], 50, 6),
        Err(ScriptError::BadPreimage)
    );
}

#[test]
fn orden_barato_primero() {
    // Con la llave equivocada y la preimagen mala, gana la llave (se comprueba antes). Con la
    // preimagen mala y el bloqueo sin cumplir, gana la preimagen. Ninguna firma se verifica.
    let ks = keys(1);
    let p = PolicyLeaf {
        after: Some(10),
        hashlock: Some((HashKind::Sha256, [0; 32])),
        ..leaf(1, &ks)
    };
    let r = run(&p, 0, 0, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0], &PRE).0;
        items[4] = vec![0; POLICY_SIG_ITEM_LEN];
    });
    assert_eq!(r, Err(ScriptError::BadSignature));
    let r = run(&p, 0, 0, |items, tx, spent| {
        *items = witness(tx, spent, &p, &ks, &[0], &PRE).0;
        let pk = ks[0].public();
        items[4] = [&pk.schnorr[..], &pk.mldsa, &[0; 64 + 4627]].concat();
    });
    assert_eq!(r, Err(ScriptError::BadPreimage));
}
