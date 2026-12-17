//! QPSBT (`QTC-PSBT-v1`): una transacción sin firmar y lo que el firmante necesita para
//! comprobarla **fuera de línea** antes de firmar. Lo arma un nodo de solo vigilancia
//! (`createqpsbt`) y lo firma la CLI con la frase (`quantic-cli firmar`), sin red.
//!
//! Formato (binario; en archivo, en hex):
//!
//! ```text
//! "QTC-PSBT-v1" ‖ magia de la red (4 B) ‖ tx sin firmar (testigos vacíos)
//! ‖ por cada entrada, en orden:
//!     valor (u64 LE) ‖ compromiso gastado (48 B)
//!     ‖ tx anterior completa sin testigos (largo ‖ bytes)
//!     ‖ banderas (u8: bit 0 = hoja y prueba, bit 1 = ruta de cartera)
//!     ‖ [hoja (largo ‖ bytes) ‖ prueba Merkle (cantidad ‖ 48 B cada una)]
//!     ‖ [cuenta, rama, índice (u32 LE cada uno)]
//! ```
//!
//! La tx anterior completa permite comprobar el valor sin confiar en quien armó el QPSBT: su
//! txid tiene que ser el de la entrada, y su salida, el valor y el compromiso declarados. Un
//! valor falso se rechaza antes de firmar, así que la tarifa que se muestra es la real. (La
//! firma ya cubre todos los montos gastados, así que un valor falso tampoco daría una tx
//! válida; la comprobación evita llegar a firmar algo engañoso.)
//!
//! La hoja y su prueba Merkle son opcionales: un nodo de solo vigilancia no conoce las llaves
//! públicas. Si vienen, el firmante comprueba que la prueba lleva de la hoja al compromiso y
//! que la hoja es la suya; si no vienen, el firmante las deriva de la frase.
use quantic_crypto::ids;
use quantic_primitives::{
    Amount, Decodable, Encodable, Hash48, Transaction, TxOut,
    encode::{DecodeError, Reader, write_bytes, write_varint},
};
use quantic_script::leaf::root_from_path;

/// Etiqueta del formato (registrada en `quantic_crypto::hash::tags`).
pub const TAG: &[u8] = quantic_crypto::hash::tags::QPSBT.as_bytes();
/// Tope de entradas.
pub const MAX_INPUTS: usize = 2_000;
/// Tope de bytes de una tx anterior (sin testigos).
pub const MAX_PREV_TX_BYTES: u64 = 1_000_000;
/// Tope de bytes de una hoja.
pub const MAX_LEAF_BYTES: u64 = 8_192;
/// Tope de hashes de una prueba Merkle.
pub const MAX_PROOF: u64 = 32;

/// Bytes de la hoja A estándar (híbrida): versión ‖ llave Schnorr ‖ llave ML-DSA-87.
pub const HOJA_A_BYTES: usize = 1 + quantic_crypto::schnorr::PK_LEN + quantic_crypto::mldsa::PK_LEN;

const HAS_LEAF: u8 = 1;
const HAS_PATH: u8 = 2;

/// Entrada de un QPSBT.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QpsbtInput {
    /// Valor gastado (quanta).
    pub value: u64,
    /// Compromiso gastado.
    pub commitment: Hash48,
    /// Transacción que creó la salida gastada (testigos vacíos).
    pub prev_tx: Transaction,
    /// Hoja con que se gasta y su prueba Merkle hasta el compromiso.
    pub leaf: Option<(Vec<u8>, Vec<Hash48>)>,
    /// Ruta en la cartera: (cuenta, rama 0/1, índice).
    pub path: Option<(u32, u32, u32)>,
}

/// QPSBT.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qpsbt {
    /// Magia de la red.
    pub magic: [u8; 4],
    /// Tx sin firmar.
    pub tx: Transaction,
    /// Una por entrada de `tx`, en el mismo orden.
    pub inputs: Vec<QpsbtInput>,
}

/// Error de un QPSBT.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum QpsbtError {
    /// No se pudo leer.
    #[error("QPSBT mal formado: {0}")]
    Decode(#[from] DecodeError),
    /// No empieza con la etiqueta.
    #[error("no es un QPSBT (falta la etiqueta QTC-PSBT-v1)")]
    Tag,
    /// Otra red.
    #[error("el QPSBT es de otra red")]
    Network,
    /// Algo no cuadra.
    #[error("QPSBT inválido: {0}")]
    Invalid(String),
}

fn sin_testigos(tx: &Transaction) -> Transaction {
    let mut t = tx.clone();
    for i in &mut t.inputs {
        i.witness = Default::default();
    }
    t
}

impl Qpsbt {
    /// Codifica.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = TAG.to_vec();
        out.extend_from_slice(&self.magic);
        sin_testigos(&self.tx).encode(&mut out);
        for i in &self.inputs {
            i.value.encode(&mut out);
            i.commitment.encode(&mut out);
            write_bytes(&mut out, &sin_testigos(&i.prev_tx).to_bytes());
            let flags =
                u8::from(i.leaf.is_some()) * HAS_LEAF + u8::from(i.path.is_some()) * HAS_PATH;
            out.push(flags);
            if let Some((leaf, proof)) = &i.leaf {
                write_bytes(&mut out, leaf);
                write_varint(&mut out, proof.len() as u64);
                for h in proof {
                    h.encode(&mut out);
                }
            }
            if let Some((a, c, n)) = i.path {
                a.encode(&mut out);
                c.encode(&mut out);
                n.encode(&mut out);
            }
        }
        out
    }

    /// En hex, como va en un archivo.
    pub fn to_hex(&self) -> String {
        self.encode().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Lee un QPSBT de la red `magic` y comprueba que cuadre (ver [`Self::check`]).
    pub fn decode(b: &[u8], magic: [u8; 4]) -> Result<Self, QpsbtError> {
        let rest = b.strip_prefix(TAG).ok_or(QpsbtError::Tag)?;
        let mut r = Reader::new(rest);
        if r.array::<4>()? != magic {
            return Err(QpsbtError::Network);
        }
        let tx = Transaction::decode(&mut r)?;
        if tx.inputs.len() > MAX_INPUTS {
            return Err(QpsbtError::Invalid(format!("más de {MAX_INPUTS} entradas")));
        }
        let mut inputs = Vec::with_capacity(tx.inputs.len());
        for _ in 0..tx.inputs.len() {
            let value = u64::decode(&mut r)?;
            let commitment = Hash48::decode(&mut r)?;
            let prev_tx = Transaction::from_bytes(&r.bytes(MAX_PREV_TX_BYTES)?)?;
            let flags = r.array::<1>()?[0];
            if flags & !(HAS_LEAF | HAS_PATH) != 0 {
                return Err(QpsbtError::Invalid("banderas desconocidas".into()));
            }
            let leaf = if flags & HAS_LEAF != 0 {
                let leaf = r.bytes(MAX_LEAF_BYTES)?;
                let n = r.len_prefix(MAX_PROOF)?;
                let mut proof = Vec::with_capacity(n);
                for _ in 0..n {
                    proof.push(Hash48::decode(&mut r)?);
                }
                Some((leaf, proof))
            } else {
                None
            };
            let path = if flags & HAS_PATH != 0 {
                Some((
                    u32::decode(&mut r)?,
                    u32::decode(&mut r)?,
                    u32::decode(&mut r)?,
                ))
            } else {
                None
            };
            inputs.push(QpsbtInput {
                value,
                commitment,
                prev_tx,
                leaf,
                path,
            });
        }
        if !r.is_empty() {
            return Err(DecodeError::TrailingBytes.into());
        }
        let q = Self { magic, tx, inputs };
        q.check()?;
        Ok(q)
    }

    /// Lee el hex de un archivo (se ignoran espacios y saltos de línea).
    pub fn from_hex(s: &str, magic: [u8; 4]) -> Result<Self, QpsbtError> {
        let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        if !s.len().is_multiple_of(2) {
            return Err(QpsbtError::Invalid("hex de largo impar".into()));
        }
        let b = (0..s.len())
            .step_by(2)
            .map(|i| {
                s.get(i..i + 2)
                    .and_then(|x| u8::from_str_radix(x, 16).ok())
                    .ok_or_else(|| QpsbtError::Invalid("no es hex".into()))
            })
            .collect::<Result<Vec<u8>, _>>()?;
        Self::decode(&b, magic)
    }

    /// Comprueba, sin red, que todo cuadre:
    /// - una entrada de datos por entrada de la tx, sin testigos y sin entradas repetidas;
    /// - el txid de cada tx anterior es el de su entrada, y su salida tiene el valor y el
    ///   compromiso declarados (no es una salida de compromiso, de valor 0);
    /// - si viene la hoja, su prueba lleva al compromiso;
    /// - la suma de entradas cubre la de salidas.
    pub fn check(&self) -> Result<(), QpsbtError> {
        let bad = |m: String| Err(QpsbtError::Invalid(m));
        if self.inputs.len() != self.tx.inputs.len() {
            return bad("una entrada de datos por cada entrada de la tx".into());
        }
        if self.tx.inputs.is_empty() || self.tx.outputs.is_empty() {
            return bad("la tx necesita entradas y salidas".into());
        }
        let mut vistos = std::collections::HashSet::new();
        for (n, (i, d)) in self.tx.inputs.iter().zip(&self.inputs).enumerate() {
            if !i.witness.0.is_empty() {
                return bad(format!("la entrada {n} ya tiene testigo"));
            }
            if i.prevout.is_null() || !vistos.insert(i.prevout) {
                return bad(format!("la entrada {n} es nula o está repetida"));
            }
            if ids::txid(&d.prev_tx) != i.prevout.txid {
                return bad(format!(
                    "la tx anterior de la entrada {n} no es la que gasta (otro txid)"
                ));
            }
            let out = usize::try_from(i.prevout.vout)
                .ok()
                .and_then(|v| d.prev_tx.outputs.get(v));
            let Some(out) = out else {
                return bad(format!(
                    "la tx anterior de la entrada {n} no tiene esa salida"
                ));
            };
            if out.is_commit() || *out != TxOut::pay(Amount(d.value), d.commitment) {
                return bad(format!(
                    "valor o compromiso falsos en la entrada {n}: la tx anterior dice {} quanta",
                    out.value.0
                ));
            }
            if let Some((leaf, proof)) = &d.leaf {
                let h = quantic_script::leaf::Leaf::decode(leaf)
                    .map(|l| l.hash())
                    .ok_or_else(|| {
                        QpsbtError::Invalid(format!("hoja ilegible en la entrada {n}"))
                    })?;
                if root_from_path(&h, proof) != Some(d.commitment) {
                    return bad(format!(
                        "la hoja de la entrada {n} no lleva a su compromiso"
                    ));
                }
            }
        }
        if self.total_in().is_none() || self.total_out().is_none() {
            return bad("montos fuera de rango".into());
        }
        if self.fee().is_none() {
            return bad("las salidas suman más que las entradas".into());
        }
        Ok(())
    }

    /// Suma de entradas.
    pub fn total_in(&self) -> Option<u64> {
        self.inputs
            .iter()
            .try_fold(0u64, |a, i| a.checked_add(i.value))
    }

    /// Suma de salidas.
    pub fn total_out(&self) -> Option<u64> {
        self.tx
            .outputs
            .iter()
            .try_fold(0u64, |a, o| a.checked_add(o.value.0))
    }

    /// Tarifa total: entradas − salidas.
    pub fn fee(&self) -> Option<u64> {
        self.total_in()?.checked_sub(self.total_out()?)
    }

    /// Firma la entrada `n` de `tx` (una copia de [`Self::tx`]) con la hoja A de `k`. Se niega
    /// si el compromiso gastado no es el de `k` o si el QPSBT pide otra hoja.
    pub fn firmar_entrada(
        &self,
        tx: &mut Transaction,
        n: usize,
        k: &crate::AccountKeys,
    ) -> Result<(), QpsbtError> {
        let d = self
            .inputs
            .get(n)
            .ok_or_else(|| QpsbtError::Invalid(format!("no hay entrada {n}")))?;
        let (c, path_a, _) = quantic_script::leaf::standard_commitment(&k.leaf_a(), &k.leaf_b());
        if c != d.commitment {
            return Err(QpsbtError::Invalid(format!(
                "la entrada {n} no es de estas llaves"
            )));
        }
        if let Some((leaf, proof)) = &d.leaf
            && (*leaf != k.leaf_a().encode() || *proof != path_a)
        {
            return Err(QpsbtError::Invalid(format!(
                "la entrada {n} pide otra hoja (solo se firma con la hoja A estándar)"
            )));
        }
        crate::builder::sign_input(tx, n, &self.spent(), k)
            .map_err(|e| QpsbtError::Invalid(format!("no se pudo firmar la entrada {n}: {e}")))
    }

    /// La tx con testigos del tamaño exacto que tendrá firmada con la hoja A estándar, dado el
    /// largo de la hoja de cada entrada: hoja ‖ prueba (48 B) ‖ firma Schnorr + ML-DSA-87.
    fn con_testigos_de_relleno(&self, leaf_lens: &[usize]) -> Transaction {
        let mut t = self.tx.clone();
        for (i, l) in t.inputs.iter_mut().zip(leaf_lens) {
            i.witness = quantic_primitives::Witness(vec![
                vec![0; *l],
                vec![0; 48],
                vec![0; quantic_crypto::schnorr::SIG_LEN + quantic_crypto::mldsa::SIG_LEN],
            ]);
        }
        t
    }

    /// vsize que tendrá la tx firmada (ver [`Self::con_testigos_de_relleno`]). Sirve para
    /// mostrar la tarifa por vbyte antes de firmar.
    pub fn vsize_firmada(&self, leaf_lens: &[usize]) -> usize {
        self.con_testigos_de_relleno(leaf_lens).vsize()
    }

    fn lens(&self) -> Vec<usize> {
        self.inputs
            .iter()
            .map(|i| i.leaf.as_ref().map_or(HOJA_A_BYTES, |(l, _)| l.len()))
            .collect()
    }

    /// [`Self::vsize_firmada`] con la hoja que trae cada entrada o, si no trae, la hoja A
    /// estándar ([`HOJA_A_BYTES`]): unos 1 900 vB por entrada (el testigo cuenta 1/4).
    pub fn vsize_estimada(&self) -> usize {
        self.vsize_firmada(&self.lens())
    }

    /// Bytes que tendrá la tx firmada, como [`Self::vsize_estimada`]: unos 7 KB por entrada.
    pub fn size_estimada(&self) -> usize {
        quantic_primitives::Encodable::to_bytes(&self.con_testigos_de_relleno(&self.lens())).len()
    }

    /// Salidas gastadas, en el orden de las entradas (lo que firma cada entrada).
    pub fn spent(&self) -> Vec<TxOut> {
        self.inputs
            .iter()
            .map(|i| TxOut::pay(Amount(i.value), i.commitment))
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use quantic_primitives::{OutPoint, TxIn, Witness};

    const MAGIA: [u8; 4] = *b"rqtc";

    fn prev(value: u64, c: Hash48) -> Transaction {
        Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: Hash48([7; 48]),
                    vout: 0,
                },
                sequence: u32::MAX,
                witness: Witness(vec![vec![1; 10]]),
            }],
            outputs: vec![
                TxOut::pay(Amount(1), Hash48([9; 48])),
                TxOut::pay(Amount(value), c),
            ],
            lock_time: 0,
            extensions: Vec::new(),
        }
    }

    fn ejemplo() -> Qpsbt {
        let c = Hash48([5; 48]);
        let p = prev(1_000, c);
        let tx = Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: ids::txid(&p),
                    vout: 1,
                },
                sequence: u32::MAX,
                witness: Witness::default(),
            }],
            outputs: vec![TxOut::pay(Amount(900), Hash48([6; 48]))],
            lock_time: 0,
            extensions: Vec::new(),
        };
        Qpsbt {
            magic: MAGIA,
            tx,
            inputs: vec![QpsbtInput {
                value: 1_000,
                commitment: c,
                prev_tx: p,
                leaf: None,
                path: Some((0, 1, 7)),
            }],
        }
    }

    #[test]
    fn ida_y_vuelta() {
        let q = ejemplo();
        let h = q.to_hex();
        assert!(h.starts_with(&TAG.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        let r = Qpsbt::from_hex(&format!("{h}\n"), MAGIA).unwrap();
        // La tx anterior viaja sin testigos (su txid no cambia).
        assert_eq!(
            ids::txid(&r.inputs[0].prev_tx),
            ids::txid(&q.inputs[0].prev_tx)
        );
        assert_eq!(r.encode(), q.encode());
        assert_eq!(r.fee(), Some(100));
        // Otra red, sin etiqueta, bytes de más, banderas desconocidas.
        assert_eq!(Qpsbt::from_hex(&h, *b"qtcm"), Err(QpsbtError::Network));
        assert_eq!(Qpsbt::decode(&q.encode()[1..], MAGIA), Err(QpsbtError::Tag));
        let mut b = q.encode();
        b.push(0);
        assert!(Qpsbt::decode(&b, MAGIA).is_err());
        let mut b = q.encode();
        let i = b.len() - 13;
        b[i] = 0x80;
        assert!(Qpsbt::decode(&b, MAGIA).is_err());
    }

    #[test]
    fn valor_falso_se_rechaza() {
        let mut q = ejemplo();
        q.inputs[0].value = 100_000;
        let e = Qpsbt::decode(&q.encode(), MAGIA).unwrap_err().to_string();
        assert!(e.contains("valor o compromiso falsos"), "{e}");
        // Con una tx anterior inventada que diga ese valor: el txid ya no es el de la entrada.
        let mut q = ejemplo();
        q.inputs[0].value = 100_000;
        q.inputs[0].prev_tx.outputs[1].value = Amount(100_000);
        let e = Qpsbt::decode(&q.encode(), MAGIA).unwrap_err().to_string();
        assert!(e.contains("otro txid"), "{e}");
        // Otro compromiso.
        let mut q = ejemplo();
        q.inputs[0].commitment = Hash48([8; 48]);
        assert!(q.check().is_err());
        // Salidas por encima de las entradas.
        let mut q = ejemplo();
        q.tx.outputs[0].value = Amount(1_001);
        assert!(q.check().unwrap_err().to_string().contains("suman más"));
        // Entrada repetida.
        let mut q = ejemplo();
        q.tx.inputs.push(q.tx.inputs[0].clone());
        q.inputs.push(q.inputs[0].clone());
        assert!(q.check().unwrap_err().to_string().contains("repetida"));
    }

    fn llaves() -> crate::AccountKeys {
        let w = crate::Wallet::from_mnemonic(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon \
             abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon \
             abandon abandon abandon art",
            "",
        )
        .unwrap();
        w.keys(
            &crate::WalletPath::receive(1, 0, 0).unwrap(),
            quantic_crypto::slhdsa::Params::Sha2_192s,
        )
        .unwrap()
    }

    /// Con las llaves de verdad: firma solo si el compromiso es suyo; una hoja con prueba
    /// que no lleva al compromiso se rechaza; el tamaño previsto es el de la tx firmada.
    #[test]
    fn firma_y_hoja() {
        let k = llaves();
        let c = crate::builder::commitment(&k);
        let mut q = ejemplo();
        let p = prev(1_000, c);
        q.tx.inputs[0].prevout.txid = ids::txid(&p);
        q.inputs[0].commitment = c;
        q.inputs[0].prev_tx = p;
        q.check().unwrap();
        let previsto = q.vsize_firmada(&[k.leaf_a().encode().len()]);
        let mut tx = q.tx.clone();
        q.firmar_entrada(&mut tx, 0, &k).unwrap();
        assert_eq!(tx.vsize(), previsto);
        assert_eq!(k.leaf_a().encode().len(), HOJA_A_BYTES);
        assert_eq!(q.vsize_estimada(), previsto);
        assert!((1_800..2_100).contains(&previsto), "{previsto}");
        assert_eq!(
            q.size_estimada(),
            quantic_primitives::Encodable::to_bytes(&tx).len()
        );
        assert!((7_000..8_000).contains(&q.size_estimada()));
        // Una entrada de otro compromiso no se firma.
        let mut otro = q.clone();
        otro.inputs[0].commitment = Hash48([1; 48]);
        let mut tx2 = otro.tx.clone();
        assert!(otro.firmar_entrada(&mut tx2, 0, &k).is_err());
        // Hoja y prueba correctas: pasan; con la prueba cambiada, no.
        let (_, path_a, _) = quantic_script::leaf::standard_commitment(&k.leaf_a(), &k.leaf_b());
        q.inputs[0].leaf = Some((k.leaf_a().encode(), path_a));
        q.check().unwrap();
        let mut tx3 = q.tx.clone();
        q.firmar_entrada(&mut tx3, 0, &k).unwrap();
        // La firma es aleatoria (hedged); hoja y prueba son las mismas.
        assert_eq!(tx3.inputs[0].witness.0[..2], tx.inputs[0].witness.0[..2]);
        q.inputs[0].leaf = Some((k.leaf_a().encode(), vec![Hash48([3; 48])]));
        assert!(q.check().unwrap_err().to_string().contains("no lleva"));
        // Hoja B (la de recuperación) con su prueba: lleva al compromiso, pero esta firma es
        // con la hoja A, así que no se firma.
        let (_, _, path_b) = quantic_script::leaf::standard_commitment(&k.leaf_a(), &k.leaf_b());
        q.inputs[0].leaf = Some((k.leaf_b().encode(), path_b));
        q.check().unwrap();
        let mut tx4 = q.tx.clone();
        assert!(q.firmar_entrada(&mut tx4, 0, &k).is_err());
    }
}
