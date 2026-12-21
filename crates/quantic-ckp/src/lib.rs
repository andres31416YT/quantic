//! Herramienta de los custodios de checkpoints (M0-9). **No usa la red**: está pensada para
//! una máquina sin conexión donde vive la llave.
//!
//! Flujo de una ceremonia (cada hora, 5 de 7 custodios):
//! 1. El coordinador publica `(red, altura, id)` del bloque a fijar.
//! 2. Cada custodio comprueba el bloque en su propio nodo, copia esos tres datos a su máquina
//!    sin conexión y corre `quantic-ckp sign`. Saca la firma (≈ 34 KB) en un medio extraíble.
//! 3. El coordinador junta ≥ 5 firmas con `quantic-ckp combine`, comprueba el resultado con
//!    `quantic-ckp verify` y lo entrega a un nodo con `submitcheckpoint`. Los nodos lo
//!    difunden solos.
//!
//! La llave de un custodio es una semilla de 128 bytes: 32 para ML-DSA-87 y 96 para
//! SLH-DSA-SHA2-256s. El archivo es texto (se puede imprimir como respaldo en papel) y lleva
//! una suma de control para detectar errores al copiarlo a mano.
#![forbid(unsafe_code)]

use anyhow::{Context, bail};
use quantic_consensus::{
    ChainParams,
    checkpoint::{self, Checkpoint, CheckpointSig},
    params::CheckpointSigner,
};
use quantic_crypto::{hash::sha3_384, mldsa, slhdsa};
use quantic_primitives::{Decodable, Encodable, Hash48};

/// Primera línea del archivo de llave.
pub const KEY_HEADER: &str = "quantic-ckp llave v1";

/// Llave de un custodio.
pub struct CustodianKey {
    mldsa_seed: [u8; 32],
    slh_seed: [u8; 96],
}

impl Drop for CustodianKey {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.mldsa_seed.zeroize();
        self.slh_seed.zeroize();
    }
}

fn checksum(seed: &[u8]) -> String {
    hex::encode(&sha3_384(seed).0[..4])
}

impl CustodianKey {
    /// Llave nueva con el generador del sistema.
    pub fn generate() -> anyhow::Result<Self> {
        Ok(Self {
            mldsa_seed: quantic_crypto::rng::array::<32>()?,
            slh_seed: quantic_crypto::rng::array::<96>()?,
        })
    }

    /// Desde los 128 bytes de semilla.
    pub fn from_seed(seed: &[u8; 128]) -> Self {
        let mut m = [0u8; 32];
        let mut s = [0u8; 96];
        m.copy_from_slice(&seed[..32]);
        s.copy_from_slice(&seed[32..]);
        Self {
            mldsa_seed: m,
            slh_seed: s,
        }
    }

    fn seed(&self) -> zeroize::Zeroizing<Vec<u8>> {
        zeroize::Zeroizing::new([&self.mldsa_seed[..], &self.slh_seed[..]].concat())
    }

    /// Archivo de texto: encabezado, semilla en hex y suma de control.
    pub fn to_file(&self) -> String {
        let seed = self.seed();
        format!(
            "{KEY_HEADER}\nsemilla: {}\ncontrol: {}\n",
            hex::encode(&seed),
            checksum(&seed)
        )
    }

    /// Lee el archivo; rechaza encabezado, largo o suma de control equivocados.
    pub fn from_file(text: &str) -> anyhow::Result<Self> {
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
        if lines.next() != Some(KEY_HEADER) {
            bail!("no es un archivo de llave de quantic-ckp (v1)");
        }
        let field = |l: Option<&str>, name: &str| -> anyhow::Result<String> {
            l.and_then(|l| l.strip_prefix(name))
                .map(|v| v.trim().replace(' ', ""))
                .with_context(|| format!("falta la línea `{name}`"))
        };
        let seed = hex::decode(field(lines.next(), "semilla:")?).context("semilla en hex")?;
        let ctl = field(lines.next(), "control:")?;
        let seed: [u8; 128] = seed
            .try_into()
            .map_err(|_| anyhow::anyhow!("la semilla tiene que tener 128 bytes"))?;
        if checksum(&seed) != ctl.to_lowercase() {
            bail!("la suma de control no coincide: la llave se copió mal");
        }
        Ok(Self::from_seed(&seed))
    }

    /// Llaves públicas, para cargarlas en los parámetros de la red.
    pub fn public(&self) -> CheckpointSigner {
        CheckpointSigner {
            mldsa_pk: mldsa::SecretKey::from_seed(&self.mldsa_seed).public(),
            slh_pk: slhdsa::public_from_seed(slhdsa::Params::Sha2_256s, &self.slh_seed),
        }
    }

    /// Firma `(altura, id)` en la red de `p` como custodio número `signer`, y comprueba la
    /// propia firma antes de entregarla (un fallo de hardware no sale de la máquina).
    pub fn sign(
        &self,
        p: &ChainParams,
        height: u64,
        id: &Hash48,
        signer: u8,
    ) -> anyhow::Result<CheckpointSig> {
        let sig = checkpoint::sign(p, height, id, signer, &self.mldsa_seed, &self.slh_seed)?;
        let me = self.public();
        let msg = checkpoint::message(p, height, id);
        mldsa::verify(&me.mldsa_pk, &msg.0, checkpoint::CTX, &sig.mldsa)
            .context("la firma ML-DSA recién hecha no verifica")?;
        slhdsa::verify(
            slhdsa::Params::Sha2_256s,
            &me.slh_pk,
            &msg.0,
            checkpoint::CTX,
            &sig.slh,
        )
        .context("la firma SLH-DSA recién hecha no verifica")?;
        Ok(sig)
    }
}

/// Llaves públicas en JSON (`{"mldsa_pk": hex, "slh_pk": hex}`).
pub fn signer_json(s: &CheckpointSigner) -> serde_json::Value {
    serde_json::json!({
        "mldsa_pk": hex::encode(&s.mldsa_pk),
        "slh_pk": hex::encode(&s.slh_pk),
    })
}

/// Lista de custodios desde JSON (arreglo de objetos como los de [`signer_json`]).
pub fn signers_from_json(v: &serde_json::Value) -> anyhow::Result<Vec<CheckpointSigner>> {
    let arr = v
        .as_array()
        .context("se esperaba un arreglo de custodios")?;
    arr.iter()
        .enumerate()
        .map(|(i, s)| {
            let get = |k: &str| -> anyhow::Result<Vec<u8>> {
                hex::decode(
                    s.get(k)
                        .and_then(|x| x.as_str())
                        .with_context(|| format!("custodio {i}: falta {k}"))?,
                )
                .with_context(|| format!("custodio {i}: {k} no es hex"))
            };
            let k = CheckpointSigner {
                mldsa_pk: get("mldsa_pk")?,
                slh_pk: get("slh_pk")?,
            };
            if k.mldsa_pk.len() != mldsa::PK_LEN || k.slh_pk.len() != 64 {
                bail!("custodio {i}: largo de llave equivocado");
            }
            Ok(k)
        })
        .collect()
}

/// Junta firmas de un mismo `(altura, id)`: ordena por custodio y descarta repetidos.
pub fn combine(
    height: u64,
    id: Hash48,
    mut sigs: Vec<CheckpointSig>,
) -> anyhow::Result<Checkpoint> {
    sigs.sort_by_key(|s| s.signer);
    sigs.dedup_by_key(|s| s.signer);
    if sigs.len() > checkpoint::MAX_SIGS {
        bail!("más de {} firmas", checkpoint::MAX_SIGS);
    }
    Ok(Checkpoint {
        height,
        block_id: id,
        sigs,
    })
}

/// Qué custodios firmaron bien. El checkpoint vale si son al menos `p.checkpoint_threshold`.
pub fn valid_signers(cp: &Checkpoint, p: &ChainParams) -> Vec<u8> {
    let msg = checkpoint::message(p, cp.height, &cp.block_id);
    cp.sigs
        .iter()
        .filter(|s| {
            p.checkpoint_signers
                .get(s.signer as usize)
                .is_some_and(|k| {
                    mldsa::verify(&k.mldsa_pk, &msg.0, checkpoint::CTX, &s.mldsa).is_ok()
                        && slhdsa::verify(
                            slhdsa::Params::Sha2_256s,
                            &k.slh_pk,
                            &msg.0,
                            checkpoint::CTX,
                            &s.slh,
                        )
                        .is_ok()
                })
        })
        .map(|s| s.signer)
        .collect()
}

/// Hex ↔ firma.
pub fn sig_from_hex(h: &str) -> anyhow::Result<CheckpointSig> {
    let b = hex::decode(h.trim()).context("firma en hex")?;
    CheckpointSig::from_bytes(&b).map_err(|e| anyhow::anyhow!("firma mal formada: {e}"))
}

/// Firma → hex.
pub fn sig_to_hex(s: &CheckpointSig) -> String {
    hex::encode(s.to_bytes())
}

/// Parámetros de una red por nombre.
pub fn network(name: &str) -> anyhow::Result<ChainParams> {
    Ok(match name {
        "mainnet" => ChainParams::mainnet(),
        "testnet" => ChainParams::testnet(),
        "regtest" => ChainParams::regtest(),
        other => bail!("red desconocida: {other}"),
    })
}

/// Calcula sin conexión el génesis de `p` con esa hora y ese mensaje (paso 3.3 y verificación
/// §4 de `docs/ceremonia-genesis.md`) y lo describe en JSON: hora, mensaje en texto y hex,
/// `bits`, nonce, raíces, txid de la coinbase, encabezado e id. No escribe nada.
pub fn genesis_json(p: &ChainParams, time: u64, note: &[u8]) -> anyhow::Result<serde_json::Value> {
    use quantic_consensus::genesis;
    use quantic_crypto::ids;
    let b = genesis::build_from(p, time, note).map_err(|e| anyhow::anyhow!("{e}"))?;
    let cb = b.txs.first().context("el génesis no tiene coinbase")?;
    Ok(serde_json::json!({
        "network": p.network.name(),
        "time": time,
        "note": String::from_utf8_lossy(note),
        "note_hex": hex::encode(note),
        "bits": format!("{:08x}", b.header.bits),
        "nonce": b.header.nonce,
        "coinbase_txid": ids::txid(cb).to_string(),
        "merkle_root": b.header.merkle_root.to_string(),
        "witness_root": b.header.witness_root.to_string(),
        "header": hex::encode(b.header.to_bytes()),
        "id": ids::block_id(&b.header).to_string(),
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// Solo regtest y mensajes `PRUEBA-NO-USAR`: nunca valores de testnet ni de mainnet.
    #[test]
    fn genesis_de_prueba_en_regtest() {
        let p = ChainParams::regtest();
        let t = quantic_consensus::genesis::REGTEST_GENESIS_TIME + 86_400;
        let j = genesis_json(&p, t, b"PRUEBA-NO-USAR genesis de regtest").unwrap();
        assert_eq!(j["network"], "regtest");
        assert_eq!(j["time"], t);
        assert_eq!(j["note"], "PRUEBA-NO-USAR genesis de regtest");
        assert_eq!(
            j["note_hex"],
            hex::encode("PRUEBA-NO-USAR genesis de regtest")
        );
        assert_eq!(j["bits"], "207fffff");
        let b = quantic_consensus::genesis::build_from(&p, t, b"PRUEBA-NO-USAR genesis de regtest")
            .unwrap();
        assert_eq!(
            j["id"],
            quantic_crypto::ids::block_id(&b.header).to_string()
        );
        assert_eq!(j["header"].as_str().unwrap().len(), 2 * 164);
        // Determinista: la misma entrada da el mismo id; otra hora, otro.
        let j2 = genesis_json(&p, t, b"PRUEBA-NO-USAR genesis de regtest").unwrap();
        assert_eq!(j, j2);
        let j3 = genesis_json(&p, t + 1, b"PRUEBA-NO-USAR genesis de regtest").unwrap();
        assert_ne!(j["id"], j3["id"]);
    }

    #[test]
    fn genesis_rechaza_datos_malos() {
        let p = ChainParams::regtest();
        let t = quantic_consensus::genesis::REGTEST_GENESIS_TIME;
        assert!(genesis_json(&p, t, b"").is_err());
        assert!(genesis_json(&p, t, &[b'P'; 81]).is_err());
        assert!(genesis_json(&p, t, b"PRUEBA-NO-USAR\n").is_err());
        assert!(genesis_json(&p, t - 1, b"PRUEBA-NO-USAR").is_err());
    }

    /// Red regtest con 7 custodios deterministas y umbral 5.
    fn ceremony() -> (ChainParams, Vec<CustodianKey>) {
        let keys: Vec<CustodianKey> = (0..7u8)
            .map(|i| CustodianKey::from_seed(&[i + 1; 128]))
            .collect();
        let mut p = ChainParams::regtest();
        p.checkpoint_signers = keys.iter().map(CustodianKey::public).collect();
        p.checkpoint_threshold = 5;
        (p, keys)
    }

    #[test]
    fn archivo_de_llave_ida_y_vuelta_y_suma_de_control() {
        let k = CustodianKey::from_seed(&[9; 128]);
        let f = k.to_file();
        let back = CustodianKey::from_file(&f).unwrap();
        assert_eq!(back.public().mldsa_pk, k.public().mldsa_pk);
        // Un dígito mal copiado se detecta.
        let i = f.find("semilla: ").unwrap() + 9;
        let mut bad = f.clone().into_bytes();
        bad[i] = if bad[i] == b'0' { b'1' } else { b'0' };
        let e = CustodianKey::from_file(std::str::from_utf8(&bad).unwrap())
            .err()
            .unwrap();
        assert!(e.to_string().contains("control"), "{e}");
        assert!(CustodianKey::from_file("otra cosa").is_err());
    }

    #[test]
    fn cinco_de_siete_valen_cuatro_no_y_otra_red_tampoco() {
        let (p, keys) = ceremony();
        let id = Hash48([3; 48]);
        let sigs: Vec<CheckpointSig> = [0u8, 2, 3, 5, 6]
            .iter()
            .map(|i| keys[*i as usize].sign(&p, 30, &id, *i).unwrap())
            .collect();
        // Desordenadas y con una repetida: combine las ordena y descarta la repetida.
        let mut mixed = sigs.clone();
        mixed.reverse();
        mixed.push(sigs[0].clone());
        let cp = combine(30, id, mixed).unwrap();
        assert_eq!(valid_signers(&cp, &p), vec![0, 2, 3, 5, 6]);
        assert!(checkpoint::verify(&cp, &p));
        // Pasa por la red tal cual.
        assert_eq!(Checkpoint::from_bytes(&cp.to_bytes()).unwrap(), cp);

        let four = combine(30, id, sigs[..4].to_vec()).unwrap();
        assert!(!checkpoint::verify(&four, &p));

        // Las mismas firmas no valen para otra altura ni para otra red.
        let other_h = combine(31, id, sigs.clone()).unwrap();
        assert!(valid_signers(&other_h, &p).is_empty());
        let mut testnet = ChainParams::testnet();
        testnet.checkpoint_signers = p.checkpoint_signers.clone();
        testnet.checkpoint_threshold = 5;
        assert!(valid_signers(&cp, &testnet).is_empty());

        // Una firma con el índice de otro custodio no cuenta.
        let mut wrong = sigs[0].clone();
        wrong.signer = 1;
        let cp = combine(30, id, vec![wrong]).unwrap();
        assert!(valid_signers(&cp, &p).is_empty());
    }

    /// H15 y H16: cinco custodios firman, pero en uno falla una sola de sus dos firmas. Son cuatro
    /// válidos: no alcanza, sea cual sea la que falla.
    #[test]
    fn cinco_firmas_con_una_mitad_mala_no_alcanzan() {
        let (p, keys) = ceremony();
        let id = Hash48([5; 48]);
        let sigs: Vec<CheckpointSig> = (0..5u8)
            .map(|i| keys[i as usize].sign(&p, 30, &id, i).unwrap())
            .collect();
        assert!(checkpoint::verify(
            &combine(30, id, sigs.clone()).unwrap(),
            &p
        ));
        let (mut sin_mldsa, mut sin_slh) = (sigs.clone(), sigs);
        sin_mldsa[4].mldsa[0] ^= 1;
        sin_slh[4].slh[0] ^= 1;
        for malas in [sin_mldsa, sin_slh] {
            let cp = combine(30, id, malas).unwrap();
            assert!(checkpoint::plausible(&cp, &p), "llega a verificar firmas");
            assert_eq!(valid_signers(&cp, &p), vec![0, 1, 2, 3]);
            assert!(!checkpoint::verify(&cp, &p));
        }
    }

    #[test]
    fn decodificar_rechaza_custodios_repetidos_y_largos_equivocados() {
        let (p, keys) = ceremony();
        let id = Hash48([4; 48]);
        let s = keys[0].sign(&p, 60, &id, 0).unwrap();
        let cp = Checkpoint {
            height: 60,
            block_id: id,
            sigs: vec![s.clone(), s.clone()],
        };
        assert!(Checkpoint::from_bytes(&cp.to_bytes()).is_err());
        let mut short = s.to_bytes();
        short.pop();
        assert!(CheckpointSig::from_bytes(&short).is_err());
        assert_eq!(sig_from_hex(&sig_to_hex(&s)).unwrap(), s);
    }

    #[test]
    fn lista_de_custodios_en_json() {
        let (p, _) = ceremony();
        let v = serde_json::Value::Array(p.checkpoint_signers.iter().map(signer_json).collect());
        let back = signers_from_json(&v).unwrap();
        assert_eq!(back.len(), 7);
        assert_eq!(back[3].slh_pk, p.checkpoint_signers[3].slh_pk);
        assert!(
            signers_from_json(&serde_json::json!([{"mldsa_pk": "00", "slh_pk": "00"}])).is_err()
        );
    }
}
