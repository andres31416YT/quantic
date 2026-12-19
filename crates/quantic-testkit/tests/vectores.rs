//! Vectores de consenso: cualquier implementación de Quantic debe reproducir estos valores.
//! Si esta prueba falla tras un cambio, ese cambio es un **hard fork**.
#![allow(clippy::unwrap_used)]

use quantic_crypto::hash::{merkle_root, sha3_384, tagged};

#[test]
fn vectores_de_hash() {
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/hashes.json")).unwrap();
    assert_eq!(
        sha3_384(b"").to_string(),
        v["sha3_384_empty"].as_str().unwrap()
    );
    assert_eq!(
        tagged("QTC-TXID-v1", &[b"abc"]).to_string(),
        v["tagged_txid_abc"].as_str().unwrap()
    );
    let l: Vec<_> = [b"a", b"b", b"c"].iter().map(|x| sha3_384(*x)).collect();
    assert_eq!(
        merkle_root(&l).to_string(),
        v["merkle_abc"].as_str().unwrap()
    );
}

/// C10: 20 bloques encadenados (bytes y límite duro → tarifa base siguiente).
#[test]
fn vectores_de_tarifa_base() {
    use quantic_consensus::fees::{base_fee_target, next_base_fee};
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/base_fee.json")).unwrap();
    let bloques = v["bloques"].as_array().unwrap();
    assert_eq!(bloques.len(), 20);
    let mut base = bloques[0]["base"].as_u64().unwrap();
    for (i, b) in bloques.iter().enumerate() {
        assert_eq!(
            base,
            b["base"].as_u64().unwrap(),
            "bloque {i}: base de entrada"
        );
        let next = next_base_fee(
            base,
            b["bytes"].as_u64().unwrap(),
            base_fee_target(b["limite_duro"].as_u64().unwrap()),
        );
        assert_eq!(next, b["base_siguiente"].as_u64().unwrap(), "bloque {i}");
        base = next;
    }
}

/// C10 (L2-4): quema por bloque. Los casos `BadAmounts` los decide la regla de tarifa no
/// negativa, que va antes que la suma; el resto, `split_block_fees`.
#[test]
fn vectores_de_quema_por_bloque() {
    use quantic_consensus::fees::split_block_fees;
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/base_fee.json")).unwrap();
    let casos = v["quema_por_bloque"]["casos"].as_array().unwrap();
    assert!(casos.len() >= 30);
    for c in casos {
        let nombre = c["nombre"].as_str().unwrap();
        let base = c["base"].as_u64().unwrap();
        let txs: Vec<(u64, u64, u64)> = c["txs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["entradas"].as_u64().unwrap(),
                    t["salidas"].as_u64().unwrap(),
                    t["vsize"].as_u64().unwrap(),
                )
            })
            .collect();
        let got = if txs.iter().any(|(e, s, _)| s > e) {
            serde_json::json!("BadAmounts")
        } else {
            match split_block_fees(txs.iter().map(|(e, s, v)| (e - s, *v)), base) {
                Some((quemado, propinas)) => {
                    serde_json::json!({"quemado": quemado, "propinas": propinas})
                }
                None => serde_json::json!("FeeBelowBase"),
            }
        };
        assert_eq!(got, c["esperado"], "{nombre}");
    }
}

/// C24 (L2-5): extensiones de transacción. Decodificar, volver a codificar, txid, wtxid y vsize.
#[test]
fn vectores_de_extensiones() {
    use quantic_crypto::ids;
    use quantic_primitives::{Decodable, Encodable, Transaction};
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/tx_extensions.json")).unwrap();
    let casos = v["casos"].as_array().unwrap();
    assert!(casos.len() >= 16);
    for c in casos {
        let nombre = c["nombre"].as_str().unwrap();
        let b = hex::decode(c["hex"].as_str().unwrap()).unwrap();
        let r = Transaction::from_bytes(&b);
        if c["esperado"] == "error" {
            assert!(r.is_err(), "{nombre}");
            continue;
        }
        let t = r.unwrap_or_else(|e| panic!("{nombre}: {e:?}"));
        let e = &c["esperado"];
        assert_eq!(t.to_bytes(), b, "{nombre}: codificación canónica");
        assert_eq!(
            ids::txid(&t).to_string(),
            e["txid"].as_str().unwrap(),
            "{nombre}"
        );
        assert_eq!(
            ids::wtxid(&t).to_string(),
            e["wtxid"].as_str().unwrap(),
            "{nombre}"
        );
        assert_eq!(t.vsize() as u64, e["vsize"].as_u64().unwrap(), "{nombre}");
        assert_eq!(
            t.extensions.len() as u64,
            e["extensiones"].as_u64().unwrap(),
            "{nombre}"
        );
        assert!(
            quantic_consensus::validation::check_tx_basic(&t).is_ok(),
            "{nombre}"
        );
    }
}

/// Encabezado de lote L2 y su raíz (QIP-0003; no es consenso).
#[test]
fn vectores_de_lote_l2() {
    use quantic_primitives::Hash48;
    use quantic_testkit::lote_l2::{EncabezadoLote, lote_de_prueba};
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/lote_l2.json")).unwrap();
    let casos = v["casos"].as_array().unwrap();
    assert!(casos.len() >= 8);
    for (i, c) in casos.iter().enumerate() {
        let nombre = c["nombre"].as_str().unwrap();
        let campo = |k: &str| hex::decode(c[k].as_str().unwrap()).unwrap();
        let h48 = |k: &str| Hash48(campo(k).try_into().unwrap());
        let e = EncabezadoLote {
            version: c["version"].as_u64().unwrap().try_into().unwrap(),
            federacion: h48("federacion"),
            numero: c["numero"].as_str().unwrap().parse().unwrap(),
            raiz_estado: h48("raiz_estado"),
            raiz_txs: h48("raiz_txs"),
            anterior: campo("anterior").try_into().unwrap(),
        };
        assert_eq!(e.to_bytes().as_slice(), campo("hex"), "{nombre}");
        assert_eq!(e.raiz().as_slice(), campo("raiz"), "{nombre}");
        if i == 0 {
            assert_eq!(e, lote_de_prueba());
        }
    }
}

/// C24 (L2-5): sighash de versión 1 (`QTC-SIGHASH-v1`) y ≥ 2 (`QTC-SH-EXT-v1`, con las
/// extensiones), y firmas reales que no valen en el otro dominio.
#[test]
fn vectores_de_sighash_con_extensiones() {
    use quantic_primitives::{
        Amount, Decodable, Extension, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
    };
    use quantic_script::{ScriptError, ScriptFlags, sighash::sighash, verify_input};
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/sighash_ext.json")).unwrap();
    let h48 = |x: &serde_json::Value| {
        Hash48(
            hex::decode(x.as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        )
    };
    let out = |x: &serde_json::Value| {
        TxOut::pay(Amount(x["valor"].as_u64().unwrap()), h48(&x["compromiso"]))
    };
    let casos = v["sighash"].as_array().unwrap();
    assert_eq!(casos.len(), 5);
    for c in casos {
        let tx = Transaction {
            version: c["version"].as_u64().unwrap() as u32,
            inputs: c["entradas"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| TxIn {
                    prevout: OutPoint {
                        txid: h48(&i["txid"]),
                        vout: i["vout"].as_u64().unwrap() as u32,
                    },
                    sequence: i["secuencia"].as_u64().unwrap() as u32,
                    witness: Witness::default(),
                })
                .collect(),
            outputs: c["salidas"].as_array().unwrap().iter().map(out).collect(),
            lock_time: c["lock_time"].as_u64().unwrap() as u32,
            extensions: c["extensiones"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| Extension {
                    kind: e["kind"].as_u64().unwrap() as u16,
                    data: hex::decode(e["datos"].as_str().unwrap()).unwrap(),
                })
                .collect(),
        };
        let spent: Vec<TxOut> = c["gastadas"].as_array().unwrap().iter().map(out).collect();
        let got = sighash(
            &tx,
            c["indice"].as_u64().unwrap() as u32,
            &spent,
            &h48(&c["hoja"]),
        );
        assert_eq!(
            got.to_string(),
            c["sighash"].as_str().unwrap(),
            "{}",
            c["nombre"]
        );
    }
    let firmas = v["firmas"].as_array().unwrap();
    assert_eq!(firmas.len(), 7);
    for c in firmas {
        let n = c["nombre"].as_str().unwrap();
        let tx = Transaction::from_bytes(&hex::decode(c["tx"].as_str().unwrap()).unwrap()).unwrap();
        let spent: Vec<TxOut> = c["gastadas"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| TxOut::from_bytes(&hex::decode(o.as_str().unwrap()).unwrap()).unwrap())
            .collect();
        let r = verify_input(&tx, 0, &spent, ScriptFlags::default());
        match c["esperado"].as_str().unwrap() {
            "ok" => assert_eq!(r, Ok(()), "{n}"),
            _ => assert_eq!(r, Err(ScriptError::BadSignature), "{n}"),
        }
    }
}

/// C13: clave, C y codificación de la salida de commit.
#[test]
fn vectores_de_commit_reveal() {
    use quantic_consensus::commit_reveal::{commit_key, commitment};
    use quantic_primitives::{Amount, Decodable, Encodable, Hash48, TxOut};
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/commit_reveal.json")).unwrap();
    let h = |k: &str| {
        Hash48(
            hex::decode(v[k].as_str().unwrap())
                .unwrap()
                .try_into()
                .unwrap(),
        )
    };
    let (leaf, txid) = (h("hash_hoja"), h("txid_reveal"));
    assert_eq!(commit_key(&leaf), h("clave"));
    assert_eq!(commitment(&txid, &leaf), h("c"));
    let out = TxOut::commit(h("clave"), h("c"));
    let hex_out = hex::encode(out.to_bytes());
    assert_eq!(hex_out, v["salida_commit_hex"].as_str().unwrap());
    assert_eq!(TxOut::from_bytes(&out.to_bytes()).unwrap(), out);
    let pay = TxOut::pay(Amount(5), Hash48([0x11; 48]));
    assert_eq!(
        hex::encode(pay.to_bytes()),
        v["salida_pago_valor_5_hex"].as_str().unwrap()
    );
    // Estricto: una salida de valor 0 sin C no decodifica.
    let truncated = &out.to_bytes()[..56];
    assert!(TxOut::from_bytes(truncated).is_err());
}

/// L2-1: bloqueos por tiempo absolutos y relativos.
#[test]
fn vectores_de_bloqueos_por_tiempo() {
    use quantic_consensus::timelock::{LockPoint, MtpLookup, is_final, sequence_locks_ok};
    use quantic_primitives::{Hash48, OutPoint, Transaction, TxIn, Witness};

    struct Lineal;
    impl MtpLookup for Lineal {
        fn median_time_past(&self, _: &Hash48, h: u64) -> Option<u64> {
            Some(1_800_000_000 + 300 * h)
        }
    }
    let u = |x: &serde_json::Value| x.as_u64().unwrap();
    let tx = |lock_time: u64, seqs: &serde_json::Value| Transaction {
        version: 1,
        inputs: seqs
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(n, s)| TxIn {
                prevout: OutPoint {
                    txid: Hash48([n as u8; 48]),
                    vout: 0,
                },
                sequence: u32::try_from(u(s)).unwrap(),
                witness: Witness::default(),
            })
            .collect(),
        outputs: Vec::new(),
        lock_time: u32::try_from(lock_time).unwrap(),
        extensions: Vec::new(),
    };
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/timelocks.json")).unwrap();
    let abs = v["absolutos"].as_array().unwrap();
    assert!(abs.len() >= 50);
    for c in abs {
        let t = tx(u(&c["lock_time"]), &c["sequences"]);
        assert_eq!(
            is_final(&t, u(&c["height"]), u(&c["mtp"])),
            c["final"].as_bool().unwrap(),
            "{c}"
        );
    }
    let rel = v["relativos"]["casos"].as_array().unwrap();
    assert!(rel.len() >= 50);
    for c in rel {
        let t = tx(0, &c["sequences"]);
        let heights: Vec<u64> = c["coin_heights"]
            .as_array()
            .unwrap()
            .iter()
            .map(u)
            .collect();
        let at = LockPoint {
            prev: Hash48::ZERO,
            height: u(&c["height"]),
            mtp: u(&c["mtp"]),
            lookup: Some(&Lineal),
        };
        assert_eq!(
            sequence_locks_ok(&t, &heights, &at),
            c["ok"].as_bool().unwrap(),
            "{c}"
        );
    }
}

/// L2-2: forma del testigo según la versión de hoja.
#[test]
fn vectores_de_versiones_de_hoja() {
    use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
    use quantic_script::{ScriptFlags, verify_input};

    let hex = |s: &str| hex::decode(s).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/leaf_versions.json")).unwrap();
    let cases = v["casos"].as_array().unwrap();
    assert!(cases.len() >= 40);
    for c in cases {
        let items: Vec<Vec<u8>> = c["testigo"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| hex(x.as_str().unwrap()))
            .collect();
        let tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: Hash48([1; 48]),
                    vout: 0,
                },
                sequence: u32::MAX,
                witness: Witness(items),
            }],
            outputs: vec![TxOut::pay(Amount(1), Hash48([2; 48]))],
            lock_time: 0,
            extensions: Vec::new(),
        };
        let commitment = Hash48::from_slice(&hex(c["compromiso"].as_str().unwrap())).unwrap();
        let spent = vec![TxOut::pay(Amount(2), commitment)];
        let show = |r: Result<(), quantic_script::ScriptError>| match r {
            Ok(()) => "ok".to_string(),
            Err(e) => format!("{e:?}"),
        };
        for (flags, key) in [
            (ScriptFlags::default(), "consenso"),
            (
                ScriptFlags {
                    recovery_active: false,
                    discourage_unknown_leaf: true,
                },
                "politica",
            ),
        ] {
            assert_eq!(
                show(verify_input(&tx, 0, &spent, flags)),
                c[key].as_str().unwrap(),
                "{} ({key})",
                c["nombre"]
            );
        }
    }
}

/// L2-3: hoja de política 0x03 (codificación, forma, compromiso, hashes de llave, hashlock y
/// bloqueos). Las firmas son de relleno: un caso que llega a ellas da `BadSignature`.
#[test]
fn vectores_de_la_hoja_de_politica() {
    use quantic_primitives::{Amount, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness};
    use quantic_script::{ScriptFlags, verify_input};

    let hex = |s: &str| hex::decode(s).unwrap();
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/policy_leaf.json")).unwrap();
    let firmas: Vec<Vec<u8>> = v["firmas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| hex(f.as_str().unwrap()))
        .collect();
    let cases = v["casos"].as_array().unwrap();
    assert!(cases.len() >= 60);
    for c in cases {
        let items: Vec<Vec<u8>> = c["testigo"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| match x.as_str() {
                Some(s) => hex(s),
                None => firmas[x["firma"].as_u64().unwrap() as usize].clone(),
            })
            .collect();
        let u32_of = |k: &str| u32::try_from(c[k].as_u64().unwrap()).unwrap();
        let tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: Hash48([1; 48]),
                    vout: 0,
                },
                sequence: u32_of("sequence"),
                witness: Witness(items),
            }],
            outputs: vec![TxOut::pay(Amount(1), Hash48([2; 48]))],
            lock_time: u32_of("lock_time"),
            extensions: Vec::new(),
        };
        let commitment = Hash48::from_slice(&hex(c["compromiso"].as_str().unwrap())).unwrap();
        let spent = vec![TxOut::pay(Amount(2), commitment)];
        let want = c["consenso"].as_str().unwrap();
        for flags in [
            ScriptFlags::default(),
            ScriptFlags {
                recovery_active: true,
                discourage_unknown_leaf: true,
            },
        ] {
            let got = match verify_input(&tx, 0, &spent, flags) {
                Ok(()) => "ok".to_string(),
                Err(e) => format!("{e:?}"),
            };
            assert_eq!(got, want, "{}", c["nombre"]);
        }
    }
}

/// L2-3: regla de costo por firma (C23).
#[test]
fn vectores_de_costo_por_firma() {
    use quantic_consensus::blocksize::{MLDSA_SIG_COST, cost};
    use quantic_script::leaf::mldsa_sig_count;

    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/sig_cost.json")).unwrap();
    assert_eq!(MLDSA_SIG_COST, v["costo_por_firma"].as_u64().unwrap());
    for c in v["conteo"].as_array().unwrap() {
        let h = hex::decode(c["hoja"].as_str().unwrap()).unwrap();
        let leaf = (!h.is_empty()).then_some(h.as_slice());
        assert_eq!(mldsa_sig_count(leaf), c["firmas"].as_u64().unwrap(), "{c}");
    }
    assert_eq!(mldsa_sig_count(None), 0);
    for c in v["costo"].as_array().unwrap() {
        let n = |k: &str| c[k].as_u64().unwrap();
        assert_eq!(cost(n("bytes"), n("firmas")), n("costo"), "{c}");
    }
}

/// Cartera: SLIP-0021 + SLIP-0027 (`docs/cartera.md`). Los valores salen de un generador Python
/// independiente (`spec/vectors/generadores/cartera.py`). No es consenso: si cambian, cambian
/// todas las direcciones de todas las carteras.
#[test]
fn vectores_de_cartera() {
    use quantic_crypto::{mldsa, schnorr, slhdsa, slip21::Node};
    use quantic_wallet::{Wallet, WalletPath};

    fn h<const N: usize>(s: &serde_json::Value) -> [u8; N] {
        hex::decode(s.as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap()
    }
    fn u(v: &serde_json::Value) -> u32 {
        u32::try_from(v.as_u64().unwrap()).unwrap()
    }

    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/cartera.json")).unwrap();
    assert_eq!(v["aplicacion"], "QTC-WALLET-v1");
    assert_eq!(v["tipo_de_direccion"], "qt-v1");
    let semillas = v["semillas"].as_array().unwrap();
    assert_eq!(semillas.len(), 2);
    let mut casos_vistos = 0;
    for s in semillas {
        let frase = s["frase"].as_str().unwrap();
        let clave = s["contrasena"].as_str().unwrap();
        let seed = bip39::Mnemonic::parse_in(bip39::Language::English, frase)
            .unwrap()
            .to_seed(clave);
        assert_eq!(seed, h::<64>(&s["semilla_bip39"]));
        let m = Node::master(&seed);
        assert_eq!(*m.as_bytes(), h::<64>(&s["m"]));
        let w = Wallet::from_mnemonic(frase, clave).unwrap();
        for c in s["casos"].as_array().unwrap() {
            let ruta = WalletPath::new(
                u(&c["moneda"]),
                u(&c["cuenta"]),
                u(&c["cambio"]),
                u(&c["indice"]),
            )
            .unwrap();
            assert_eq!(ruta.to_string(), c["ruta"].as_str().unwrap());
            // Nodos intermedios, nivel por nivel, cuando el vector los trae.
            if let Some(nodos) = c.get("nodos_ml_dsa_87") {
                let mut n = m.clone();
                let mut etiquetas: Vec<String> = ruta.labels("ML-DSA-87").to_vec();
                etiquetas.push("seed".into());
                let nodos = nodos.as_array().unwrap();
                assert_eq!(nodos.len(), etiquetas.len());
                for (e, esperado) in etiquetas.iter().zip(nodos) {
                    assert_eq!(esperado["etiqueta"], e.as_str());
                    n = n.child(e.as_bytes());
                    assert_eq!(*n.as_bytes(), h::<64>(&esperado["nodo"]), "{ruta}: {e}");
                }
            }
            // Cada insumo, y las llaves que arma la cartera con ellos.
            let ml = h::<32>(&c["ML-DSA-87"]["seed"]);
            assert_eq!(*w.mldsa_seed(&ruta), ml, "{ruta}: ML-DSA-87");
            let slh = &c["SLH-DSA-SHA2-256s"];
            let mut slh_seed = [0u8; 96];
            slh_seed[..32].copy_from_slice(&h::<32>(&slh["SK.seed"]));
            slh_seed[32..64].copy_from_slice(&h::<32>(&slh["SK.prf"]));
            slh_seed[64..].copy_from_slice(&h::<32>(&slh["PK.seed"]));
            assert_eq!(
                *w.slh_seed(&ruta, slhdsa::Params::Sha2_256s),
                slh_seed,
                "{ruta}: SLH-DSA"
            );
            let (sk, intento) = w.schnorr_key(&ruta).unwrap();
            assert_eq!(
                u64::from(intento),
                c["BIP-340"]["intento"].as_u64().unwrap()
            );
            let esperado = schnorr::SecretKey::from_bytes(&h::<32>(&c["BIP-340"]["sk"])).unwrap();
            assert_eq!(sk.public(), esperado.public(), "{ruta}: BIP-340");
            let k = w.keys(&ruta, slhdsa::Params::Sha2_256s).unwrap();
            assert_eq!(k.hybrid.schnorr.public(), esperado.public());
            assert_eq!(
                k.hybrid.mldsa.public(),
                mldsa::SecretKey::from_seed(&ml).public()
            );
            assert_eq!(*k.slh_seed, slh_seed);
            casos_vistos += 1;
        }
    }
    assert_eq!(casos_vistos, 12);
}

/// Vectores oficiales de SLIP-0027 (`spec/vectors/externos/slip-0027.json`, copia sin cambios de
/// `satoshilabs/slips`). Todos los valores de entrada salen de nuestra SLIP-0021; en los
/// esquemas que usamos, además, la llave pública coincide (`public_key_hash` = SHA-256).
#[test]
fn vectores_externos_slip_0027() {
    use quantic_crypto::{hash::sha256, mldsa, slhdsa, slip21::Node};

    // Semilla BIP-39 de "all all … all" (12 palabras), sin contraseña: la de SLIP-0021/0027.
    let s = bip39::Mnemonic::parse_in(bip39::Language::English, ["all"; 12].join(" "))
        .unwrap()
        .to_seed("");
    let m = Node::master(&s);
    let v: serde_json::Value = serde_json::from_str(include_str!(
        "../../../spec/vectors/externos/slip-0027.json"
    ))
    .unwrap();
    let (mut casos, mut insumos, mut llaves) = (0, 0, 0);
    for c in v.as_array().unwrap() {
        let path: Vec<&str> = c["path"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        let nodo = m.path(&path);
        let mut valores = std::collections::BTreeMap::new();
        for (etiqueta, valor) in c["input_values"].as_object().unwrap() {
            let esperado = hex::decode(valor.as_str().unwrap()).unwrap();
            let k = nodo.child(etiqueta.as_bytes());
            assert_eq!(
                k.key()[..esperado.len()],
                esperado[..],
                "{}: {etiqueta}",
                c["description"]
            );
            valores.insert(etiqueta.as_str(), esperado);
            insumos += 1;
        }
        let pk = match c["scheme"].as_str().unwrap() {
            "ML-DSA-87" => {
                let seed: [u8; 32] = valores["seed"].clone().try_into().unwrap();
                Some(mldsa::SecretKey::from_seed(&seed).public())
            }
            esquema @ ("SLH-DSA-SHA2-256s" | "SLH-DSA-SHA2-192s") => {
                let p = if esquema.ends_with("256s") {
                    slhdsa::Params::Sha2_256s
                } else {
                    slhdsa::Params::Sha2_192s
                };
                let mut seed = [0u8; 96];
                for (chunk, l) in seed.chunks_mut(p.n()).zip(["SK.seed", "SK.prf", "PK.seed"]) {
                    chunk.copy_from_slice(&valores[l]);
                }
                Some(slhdsa::public_from_seed(p, &seed))
            }
            _ => None,
        };
        if let Some(pk) = pk {
            assert_eq!(
                hex::encode(sha256(&pk)),
                c["public_key_hash"].as_str().unwrap(),
                "{}",
                c["description"]
            );
            llaves += 1;
        }
        casos += 1;
    }
    assert_eq!((casos, insumos, llaves), (148, 346, 3));
}

/// C18: génesis armados por `spec/vectors/generadores/genesis.py` (implementación independiente)
/// y por `genesis::build_from`, byte a byte. Los casos `PRUEBA-NO-USAR` usan la dificultad de
/// testnet y mainnet con hora y mensaje ficticios: no son el génesis de ninguna red.
#[test]
fn vectores_de_genesis() {
    use quantic_consensus::{ChainParams, Network, genesis};
    use quantic_crypto::ids;
    use quantic_primitives::Encodable;
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/genesis.json")).unwrap();
    let casos = v["casos"].as_array().unwrap();
    assert_eq!(casos.len(), 3);
    for c in casos {
        let nombre = c["nombre"].as_str().unwrap();
        let p = ChainParams::from_name(c["parametros"].as_str().unwrap()).unwrap();
        assert_eq!(
            format!("{:08x}", p.pow_limit_bits),
            c["bits"].as_str().unwrap(),
            "{nombre}"
        );
        let note = c["note"].as_str().unwrap().as_bytes();
        assert_eq!(hex::encode(note), c["note_hex"].as_str().unwrap());
        if p.network != Network::Regtest {
            assert!(note.starts_with(b"PRUEBA-NO-USAR"), "{nombre}");
        }
        let b = genesis::build_from(&p, c["time"].as_u64().unwrap(), note).unwrap();
        let cb = &b.txs[0];
        let s = |k: &str| c[k].as_str().unwrap().to_string();
        assert_eq!(hex::encode(cb.to_bytes()), s("coinbase"), "{nombre}");
        assert_eq!(ids::txid(cb).to_string(), s("coinbase_txid"), "{nombre}");
        assert_eq!(ids::wtxid(cb).to_string(), s("coinbase_wtxid"), "{nombre}");
        assert_eq!(
            b.header.merkle_root.to_string(),
            s("merkle_root"),
            "{nombre}"
        );
        assert_eq!(
            b.header.witness_root.to_string(),
            s("witness_root"),
            "{nombre}"
        );
        assert_eq!(
            u64::from(b.header.nonce),
            c["nonce"].as_u64().unwrap(),
            "{nombre}"
        );
        assert_eq!(hex::encode(b.header.to_bytes()), s("header"), "{nombre}");
        assert_eq!(ids::block_id(&b.header).to_string(), s("id"), "{nombre}");
        if p.network == Network::Regtest {
            assert_eq!(
                genesis::genesis(&p),
                Some(b),
                "el génesis de regtest es este"
            );
        }
    }
}

/// `spec/vectors/asert.json` (generado por `generadores/asert.py`, independiente): cadenas
/// enteras de mainnet y testnet con su dificultad bloque a bloque, en la fase de arranque, en la
/// transición y después. `pow::next_bits` tiene que dar los mismos `bits` en cada altura.
#[test]
fn vectores_de_asert() {
    use quantic_consensus::{
        ChainParams,
        pow::{AsertAnchor, next_bits},
    };
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/vectors/asert.json")).unwrap();
    let par = &v["parametros"];
    let g = par["genesis_time"].as_u64().unwrap();
    for red in ["mainnet", "testnet"] {
        let p = ChainParams::from_name(red).unwrap();
        assert_eq!(par["target_spacing"], p.target_spacing);
        assert_eq!(par["asert_half_life"], p.asert_half_life);
        assert_eq!(par["asert_launch_half_life"], p.asert_launch_half_life);
        assert_eq!(par["asert_launch_height"], p.asert_launch_height);
        assert_eq!(par["pow_limit_bits"], format!("{:08x}", p.pow_limit_bits));
        assert_eq!(
            par["asert_anchor_bits"][red].as_str(),
            p.asert_anchor_bits.map(|b| format!("{b:08x}")).as_deref(),
            "{red}"
        );
    }
    let casos = v["casos"].as_array().unwrap();
    assert_eq!(casos.len(), 5);
    for c in casos {
        let nombre = c["nombre"].as_str().unwrap();
        let p = ChainParams::from_name(c["red"].as_str().unwrap()).unwrap();
        let esperados = c["bits"].as_array().unwrap();
        let mut a = AsertAnchor::new(g, p.pow_limit_bits);
        let (mut h, mut t) = (0u64, g);
        for tramo in c["tramos"].as_array().unwrap() {
            let (n, dt) = (tramo[0].as_u64().unwrap(), tramo[1].as_u64().unwrap());
            for _ in 0..n {
                let bits = next_bits(&p, &a, h, t).unwrap();
                assert_eq!(
                    format!("{bits:08x}"),
                    esperados[h as usize].as_str().unwrap(),
                    "{nombre}: bloque {}",
                    h + 1
                );
                h += 1;
                t += dt;
                a.observe(&p, h, t, bits);
            }
        }
        assert_eq!(h as usize, esperados.len(), "{nombre}");
    }
    // Adelanto máximo de la hora de un bloque según su altura: `max_future_secs`, el límite que
    // aplican `check_header`, la presincronización y `submitauxblock` (que los tres coinciden lo
    // comprueba `hora_futura_arranque.rs`).
    use quantic_consensus::validation::max_future_secs;
    let casos = v["hora_futura"]["casos"].as_array().unwrap();
    assert_eq!(casos.len(), 106);
    for c in casos {
        let p = ChainParams::from_name(c["red"].as_str().unwrap()).unwrap();
        let altura = c["altura"].as_u64().unwrap();
        let adelanto = c["adelanto"].as_u64().unwrap();
        assert_eq!(
            adelanto <= max_future_secs(&p, altura),
            c["acepta"].as_bool().unwrap(),
            "{c}"
        );
    }
}
