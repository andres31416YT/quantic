//! Pruebas unitarias de hojas, sighash y verificación de entradas.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use quantic_crypto::{hybrid, mldsa, schnorr, slhdsa};
use quantic_primitives::{
    Amount, Decodable, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};

use crate::{
    leaf::{Leaf, MAX_DEPTH, branch, root_from_path, standard_commitment},
    sighash::sighash,
    verify::{RECOVERY_CTX, ScriptError, ScriptFlags, verify_input},
};

const SLH_SEED: [u8; 96] = [0x33; 96];

fn hybrid_key() -> hybrid::SecretKey {
    hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[7; 32]).unwrap(),
        mldsa: mldsa::SecretKey::from_seed(&[8; 32]),
    }
}

fn leaves() -> (Leaf, Leaf) {
    let a = Leaf::Hybrid(hybrid_key().public());
    let b = Leaf::Recovery {
        params: slhdsa::Params::Sha2_192s,
        pk: slhdsa::public_from_seed(slhdsa::Params::Sha2_192s, &SLH_SEED),
    };
    (a, b)
}

fn proof_bytes(p: &[Hash48]) -> Vec<u8> {
    p.iter().flat_map(|h| h.0).collect()
}

/// Tx de 1 entrada que gasta una salida comprometida con las hojas estándar.
fn spend() -> (Transaction, Vec<TxOut>) {
    let (a, b) = leaves();
    let (root, _, _) = standard_commitment(&a, &b);
    let prev = TxOut::pay(Amount(50_000), root);
    let tx = Transaction {
        version: 1,
        inputs: vec![TxIn {
            prevout: OutPoint {
                txid: Hash48([1; 48]),
                vout: 0,
            },
            sequence: u32::MAX,
            witness: Witness::default(),
        }],
        outputs: vec![TxOut::pay(Amount(40_000), Hash48([2; 48]))],
        lock_time: 0,
        extensions: Vec::new(),
    };
    (tx, vec![prev])
}

/// Firma la entrada 0 con la hoja A.
fn sign_hybrid(tx: &mut Transaction, spent: &[TxOut]) {
    let (a, b) = leaves();
    let (_, pa, _) = standard_commitment(&a, &b);
    let msg = sighash(tx, 0, spent, &a.hash());
    let sig = hybrid_key().sign(&msg.0).unwrap();
    tx.inputs[0].witness = Witness(vec![
        a.encode(),
        proof_bytes(&pa),
        [&sig.schnorr[..], &sig.mldsa].concat(),
    ]);
}

// ------------------------------------------------------------------- hojas

#[test]
fn hojas_ida_y_vuelta() {
    let (a, b) = leaves();
    for l in [
        a,
        b,
        Leaf::Recovery {
            params: slhdsa::Params::Sha2_256s,
            pk: vec![9; 64],
        },
        Leaf::Unknown {
            version: 0x7f,
            data: vec![1, 2, 3],
        },
        Leaf::Unknown {
            version: 0x04,
            data: vec![],
        },
    ] {
        assert_eq!(Leaf::decode(&l.encode()), Some(l));
    }
}

#[test]
fn hojas_con_largos_incorrectos_no_decodifican() {
    let (a, b) = leaves();
    let mut ea = a.encode();
    ea.push(0);
    assert_eq!(Leaf::decode(&ea), None, "híbrida larga");
    assert_eq!(Leaf::decode(&a.encode()[..100]), None, "híbrida corta");
    let mut eb = b.encode();
    eb.pop();
    assert_eq!(Leaf::decode(&eb), None, "recuperación corta");
    assert_eq!(
        Leaf::decode(&[0x02, 0x09, 0, 0]),
        None,
        "parámetros SLH desconocidos"
    );
    assert_eq!(Leaf::decode(&[0x02]), None, "recuperación sin parámetros");
    assert_eq!(Leaf::decode(&[]), None, "vacía");
}

#[test]
fn rama_conmutativa_y_hojas_distintas_dan_hashes_distintos() {
    let (a, b) = leaves();
    let (ha, hb) = (a.hash(), b.hash());
    assert_ne!(ha, hb);
    assert_eq!(branch(&ha, &hb), branch(&hb, &ha));
    // Un nodo interno no se confunde con una hoja (etiquetas distintas).
    assert_ne!(
        branch(&ha, &hb),
        Leaf::Unknown {
            version: 0,
            data: [ha.0, hb.0].concat()
        }
        .hash()
    );
}

#[test]
fn prueba_de_mas_de_8_niveles_no_vale() {
    let h = Hash48([5; 48]);
    assert!(root_from_path(&h, &vec![h; MAX_DEPTH]).is_some());
    assert!(root_from_path(&h, &vec![h; MAX_DEPTH + 1]).is_none());
    assert_eq!(
        root_from_path(&h, &[]),
        Some(h),
        "sin prueba, la raíz es la hoja"
    );
}

#[test]
fn compromiso_estandar_las_dos_pruebas_llegan_a_la_raiz() {
    let (a, b) = leaves();
    let (root, pa, pb) = standard_commitment(&a, &b);
    assert_eq!(root_from_path(&a.hash(), &pa), Some(root));
    assert_eq!(root_from_path(&b.hash(), &pb), Some(root));
}

// ------------------------------------------------------------------ sighash

#[test]
fn sighash_cubre_todo_menos_los_testigos() {
    let (tx, spent) = spend();
    let lh = Hash48([3; 48]);
    let base = sighash(&tx, 0, &spent, &lh);
    let mut cambios: Vec<(&str, Transaction, Vec<TxOut>, u32, Hash48)> = Vec::new();
    let mut t = tx.clone();
    t.version = 2;
    cambios.push(("versión", t, spent.clone(), 0, lh));
    let mut t = tx.clone();
    t.inputs[0].prevout.vout = 1;
    cambios.push(("prevout", t, spent.clone(), 0, lh));
    let mut t = tx.clone();
    t.inputs[0].sequence = 0;
    cambios.push(("secuencia", t, spent.clone(), 0, lh));
    let mut s = spent.clone();
    s[0].value = Amount(50_001);
    cambios.push(("monto gastado", tx.clone(), s, 0, lh));
    let mut t = tx.clone();
    t.outputs[0].value = Amount(39_999);
    cambios.push(("salida", t, spent.clone(), 0, lh));
    let mut t = tx.clone();
    t.lock_time = 1;
    cambios.push(("lock_time", t, spent.clone(), 0, lh));
    cambios.push(("índice", tx.clone(), spent.clone(), 1, lh));
    cambios.push(("hoja", tx.clone(), spent.clone(), 0, Hash48([4; 48])));
    for (qué, t, s, i, l) in cambios {
        assert_ne!(sighash(&t, i, &s, &l), base, "{qué} no cambió el sighash");
    }
    let mut t = tx.clone();
    t.inputs[0].witness = Witness(vec![vec![1, 2, 3]]);
    assert_eq!(sighash(&t, 0, &spent, &lh), base, "el testigo no entra");
}

#[test]
fn sighash_v2_cubre_las_extensiones() {
    use quantic_primitives::Extension;
    let (mut tx, spent) = spend();
    tx.version = 2;
    let lh = Hash48([3; 48]);
    let sin = sighash(&tx, 0, &spent, &lh);
    let mut con = tx.clone();
    con.extensions.push(Extension {
        kind: 1,
        data: vec![],
    });
    let base = sighash(&con, 0, &spent, &lh);
    assert_ne!(base, sin, "agregar una extensión vacía");
    let mut t = con.clone();
    t.extensions[0].data.push(0);
    assert_ne!(sighash(&t, 0, &spent, &lh), base, "datos");
    let mut t = con.clone();
    t.extensions[0].kind = 2;
    assert_ne!(sighash(&t, 0, &spent, &lh), base, "clase");
    let mut t = con.clone();
    t.extensions.push(Extension {
        kind: 9,
        data: vec![7; 3],
    });
    assert_ne!(sighash(&t, 0, &spent, &lh), base, "otra extensión");
    // Con versión 1 el mensaje no cambió: mismo cálculo que antes de L2-5.
    let (v1, spent) = spend();
    assert_eq!(v1.version, 1);
    assert_eq!(
        sighash(&v1, 0, &spent, &lh),
        quantic_crypto::hash::tagged(
            quantic_crypto::hash::tags::SIGHASH,
            &[
                &1u32.to_le_bytes(),
                &quantic_crypto::hash::tagged(
                    "Quantic/sh-prevouts",
                    &[&{
                        let mut b = Vec::new();
                        for i in &v1.inputs {
                            i.prevout.encode(&mut b);
                        }
                        b
                    }]
                )
                .0,
                &quantic_crypto::hash::tagged(
                    "Quantic/sh-sequences",
                    &[&{
                        let mut b = Vec::new();
                        for i in &v1.inputs {
                            i.sequence.encode(&mut b);
                        }
                        b
                    }]
                )
                .0,
                &quantic_crypto::hash::tagged(
                    "Quantic/sh-spent",
                    &[&{
                        let mut b = Vec::new();
                        for o in &spent {
                            o.encode(&mut b);
                        }
                        b
                    }]
                )
                .0,
                &quantic_crypto::hash::tagged("Quantic/sh-outputs", &[&v1.outputs.to_bytes()]).0,
                &v1.lock_time.to_le_bytes(),
                &0u32.to_le_bytes(),
                &lh.0,
            ],
        )
    );
}

// ------------------------------------------------------------- verificación

#[test]
fn gasto_hibrido_valido() {
    let (mut tx, spent) = spend();
    sign_hybrid(&mut tx, &spent);
    assert_eq!(verify_input(&tx, 0, &spent, ScriptFlags::default()), Ok(()));
}

#[test]
fn firma_alterada_o_de_otra_tx_no_vale() {
    let (mut tx, spent) = spend();
    sign_hybrid(&mut tx, &spent);
    let f = ScriptFlags::default();
    // Un bit de la parte Schnorr, otro de la ML-DSA: cualquiera de las dos basta para fallar.
    for i in [10, schnorr::SIG_LEN + 500] {
        let mut t = tx.clone();
        t.inputs[0].witness.0[2][i] ^= 1;
        assert_eq!(
            verify_input(&t, 0, &spent, f),
            Err(ScriptError::BadSignature),
            "byte {i}"
        );
    }
    // Misma firma, otra salida: el sighash cambia.
    let mut t = tx.clone();
    t.outputs[0].value = Amount(1);
    assert_eq!(
        verify_input(&t, 0, &spent, f),
        Err(ScriptError::BadSignature)
    );
}

#[test]
fn testigos_mal_formados() {
    let (mut tx, spent) = spend();
    sign_hybrid(&mut tx, &spent);
    let f = ScriptFlags::default();
    let w = tx.inputs[0].witness.0.clone();
    let casos: Vec<(&str, Vec<Vec<u8>>)> = vec![
        ("2 elementos", w[..2].to_vec()),
        ("4 elementos", [w.clone(), vec![vec![]]].concat()),
        (
            "prueba de largo no múltiplo de 48",
            vec![w[0].clone(), vec![0; 47], w[2].clone()],
        ),
        (
            "hoja ilegible",
            vec![vec![0x01, 0x00], w[1].clone(), w[2].clone()],
        ),
        (
            "firma corta",
            vec![w[0].clone(), w[1].clone(), w[2][..100].to_vec()],
        ),
    ];
    for (qué, wit) in casos {
        let mut t = tx.clone();
        t.inputs[0].witness = Witness(wit);
        assert_eq!(
            verify_input(&t, 0, &spent, f),
            Err(ScriptError::BadWitness),
            "{qué}"
        );
    }
    assert_eq!(
        verify_input(&tx, 1, &spent, f),
        Err(ScriptError::BadWitness),
        "índice fuera"
    );
    assert_eq!(
        verify_input(&tx, 0, &[], f),
        Err(ScriptError::BadWitness),
        "sin salida gastada"
    );
}

#[test]
fn hoja_o_prueba_que_no_es_del_compromiso() {
    let (mut tx, spent) = spend();
    sign_hybrid(&mut tx, &spent);
    let f = ScriptFlags::default();
    let mut t = tx.clone();
    t.inputs[0].witness.0[1] = vec![0xaa; 48];
    assert_eq!(
        verify_input(&t, 0, &spent, f),
        Err(ScriptError::CommitmentMismatch)
    );
    // Otra llave híbrida válida, pero no comprometida.
    let otra = hybrid::SecretKey {
        schnorr: schnorr::SecretKey::from_bytes(&[9; 32]).unwrap(),
        mldsa: mldsa::SecretKey::from_seed(&[9; 32]),
    };
    let mut t = tx.clone();
    t.inputs[0].witness.0[0] = Leaf::Hybrid(otra.public()).encode();
    assert_eq!(
        verify_input(&t, 0, &spent, f),
        Err(ScriptError::CommitmentMismatch)
    );
}

#[test]
fn hoja_de_recuperacion_solo_con_la_valvula() {
    let (mut tx, spent) = spend();
    let (a, b) = leaves();
    let (_, _, pb) = standard_commitment(&a, &b);
    let msg = sighash(&tx, 0, &spent, &b.hash());
    let sig = slhdsa::sign(slhdsa::Params::Sha2_192s, &SLH_SEED, &msg.0, RECOVERY_CTX).unwrap();
    tx.inputs[0].witness = Witness(vec![b.encode(), proof_bytes(&pb), sig]);
    assert_eq!(
        verify_input(&tx, 0, &spent, ScriptFlags::default()),
        Err(ScriptError::RecoveryNotActive)
    );
    let activa = ScriptFlags {
        recovery_active: true,
        ..ScriptFlags::default()
    };
    assert_eq!(verify_input(&tx, 0, &spent, activa), Ok(()));
    tx.inputs[0].witness.0[2][0] ^= 1;
    assert_eq!(
        verify_input(&tx, 0, &spent, activa),
        Err(ScriptError::BadSignature)
    );
}

#[test]
fn hoja_desconocida_vale_en_consenso_y_no_en_politica() {
    let (mut tx, mut spent) = spend();
    let u = Leaf::Unknown {
        version: 0x42,
        data: vec![1, 2, 3],
    };
    spent[0].commitment = u.hash();
    tx.inputs[0].witness = Witness(vec![u.encode(), vec![], vec![]]);
    assert_eq!(verify_input(&tx, 0, &spent, ScriptFlags::default()), Ok(()));
    let politica = ScriptFlags {
        discourage_unknown_leaf: true,
        ..ScriptFlags::default()
    };
    assert_eq!(
        verify_input(&tx, 0, &spent, politica),
        Err(ScriptError::NonStandardLeaf)
    );
}

// ------------------------------------------------------ versiones de hoja (L2-2)

/// Gasto de una salida comprometida solo con la hoja desconocida `u` (prueba vacía), con
/// `extra` elementos de testigo detrás de la hoja (el primero, si hay, es la prueba).
fn unknown_spend(u: &Leaf, items: usize) -> (Transaction, Vec<TxOut>) {
    let (mut tx, mut spent) = spend();
    spent[0].commitment = u.hash();
    let mut w = vec![u.encode()];
    if items > 1 {
        w.push(Vec::new()); // prueba vacía: la hoja es la raíz
    }
    for i in 2..items {
        w.push(vec![i as u8; i * 100]);
    }
    tx.inputs[0].witness = Witness(w);
    (tx, spent)
}

const POLITICA: ScriptFlags = ScriptFlags {
    recovery_active: false,
    discourage_unknown_leaf: true,
};

#[test]
fn hoja_desconocida_vale_con_1_3_5_y_16_elementos() {
    let u = Leaf::Unknown {
        version: 0x42,
        data: vec![7; 10],
    };
    for n in [1, 2, 3, 5, 16] {
        let (tx, spent) = unknown_spend(&u, n);
        assert_eq!(
            verify_input(&tx, 0, &spent, ScriptFlags::default()),
            Ok(()),
            "{n} elementos"
        );
        assert_eq!(
            verify_input(&tx, 0, &spent, POLITICA),
            Err(ScriptError::NonStandardLeaf),
            "{n} elementos"
        );
        // Ida y vuelta por la red: el testigo de 16 elementos se codifica y decodifica igual.
        let back = Transaction::from_bytes(&tx.to_bytes()).unwrap();
        assert_eq!(back, tx);
    }
}

#[test]
fn diecisiete_elementos_no_decodifican_ni_verifican() {
    let u = Leaf::Unknown {
        version: 0x42,
        data: vec![],
    };
    let (tx, spent) = unknown_spend(&u, 17);
    assert!(
        Transaction::from_bytes(&tx.to_bytes()).is_err(),
        "decodificación"
    );
    assert_eq!(
        verify_input(&tx, 0, &spent, ScriptFlags::default()),
        Err(ScriptError::BadWitness),
        "armado en memoria"
    );
}

#[test]
fn hoja_desconocida_con_prueba_y_elementos_de_mas_sigue_atada_al_compromiso() {
    let (a, _) = leaves();
    let u = Leaf::Unknown {
        version: 0x7e,
        data: vec![1, 2, 3],
    };
    let root = branch(&a.hash(), &u.hash());
    let (mut tx, mut spent) = spend();
    spent[0].commitment = root;
    let w = |proof: Vec<u8>| Witness(vec![u.encode(), proof, vec![1; 40], vec![], vec![2]]);
    tx.inputs[0].witness = w(a.hash().0.to_vec());
    assert_eq!(verify_input(&tx, 0, &spent, ScriptFlags::default()), Ok(()));
    tx.inputs[0].witness = w(vec![0xaa; 48]);
    assert_eq!(
        verify_input(&tx, 0, &spent, ScriptFlags::default()),
        Err(ScriptError::CommitmentMismatch)
    );
    tx.inputs[0].witness = w(vec![0xaa; 47]);
    assert_eq!(
        verify_input(&tx, 0, &spent, ScriptFlags::default()),
        Err(ScriptError::BadWitness),
        "prueba de largo no múltiplo de 48"
    );
}

#[test]
fn hojas_conocidas_siguen_exigiendo_exactamente_3_elementos() {
    let (mut tx, spent) = spend();
    sign_hybrid(&mut tx, &spent);
    let good = tx.inputs[0].witness.0.clone();
    let f = ScriptFlags::default();
    for wit in [
        vec![good[0].clone()],
        good[..2].to_vec(),
        [good.clone(), vec![vec![]]].concat(),
        [good.clone(), vec![vec![1; 10], vec![2]]].concat(),
    ] {
        let n = wit.len();
        let mut t = tx.clone();
        t.inputs[0].witness = Witness(wit);
        assert_eq!(
            verify_input(&t, 0, &spent, f),
            Err(ScriptError::BadWitness),
            "0x01 con {n}"
        );
    }
    // La hoja B, igual (aunque la válvula esté activa).
    let (_, b) = leaves();
    let (a, _) = leaves();
    let (_, _, pb) = standard_commitment(&a, &b);
    let activa = ScriptFlags {
        recovery_active: true,
        ..ScriptFlags::default()
    };
    let mut t = tx.clone();
    t.inputs[0].witness = Witness(vec![b.encode(), proof_bytes(&pb), vec![0; 10], vec![]]);
    assert_eq!(
        verify_input(&t, 0, &spent, activa),
        Err(ScriptError::BadWitness),
        "0x02 con 4"
    );
}

#[test]
fn commit_reveal_solo_para_hojas_con_llaves_hibridas() {
    let (a, b) = leaves();
    assert!(a.needs_commit_reveal());
    assert!(!b.needs_commit_reveal());
    for version in [0x00, 0x03, 0x42, 0xff] {
        assert!(
            !Leaf::Unknown {
                version,
                data: vec![]
            }
            .needs_commit_reveal()
        );
    }
}
