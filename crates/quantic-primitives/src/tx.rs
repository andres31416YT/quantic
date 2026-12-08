//! Transacciones UTXO con testigo segregado y versionado.
//!
//! * `txid`  = SHA3-384 de la serialización **sin** testigos (no maleable).
//! * `wtxid` = SHA3-384 de la serialización **con** testigos.
//! * Cada salida guarda solo `commitment` = raíz Merkle (SHA3-384) de sus hojas de gasto;
//!   las llaves públicas no se publican hasta gastar.
use crate::{
    Amount, Hash48,
    encode::{Decodable, DecodeError, Encodable, Reader, write_bytes, write_varint},
};

/// Tope de elementos por testigo.
pub const MAX_WITNESS_ITEMS: u64 = 16;
/// Tope de bytes por elemento de testigo (cabe una firma SLH-DSA-SHA2-256s de 29 792 B).
pub const MAX_WITNESS_ITEM_BYTES: u64 = 32 * 1024;

/// Referencia a una salida previa.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct OutPoint {
    /// Transacción que creó la salida.
    pub txid: Hash48,
    /// Índice de la salida.
    pub vout: u32,
}

impl OutPoint {
    /// Marcador de la entrada de la coinbase.
    pub const NULL: OutPoint = OutPoint {
        txid: Hash48::ZERO,
        vout: u32::MAX,
    };
    /// ¿Es la entrada nula de una coinbase?
    pub fn is_null(&self) -> bool {
        *self == Self::NULL
    }
}

/// Pila de testigo: la interpreta `quantic-script` según la versión de hoja.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Witness(pub Vec<Vec<u8>>);

impl Witness {
    /// Bytes serializados del testigo (para peso y tarifas).
    pub fn encoded_len(&self) -> usize {
        self.to_bytes().len()
    }
}

/// Entrada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxIn {
    /// Salida que se gasta.
    pub prevout: OutPoint,
    /// Secuencia: bloqueo relativo de BIP-68, aplicado en consenso a toda versión de tx (C21).
    /// `0xFFFF_FFFF` en todas las entradas también anula el `lock_time` (C20).
    pub sequence: u32,
    /// Testigo (no entra en el txid).
    pub witness: Witness,
}

/// Salida.
///
/// Una salida de valor 0 es un **commit** de commit-reveal (C13): no entra al UTXO,
/// `commitment` es la clave `H("Quantic/commit-key" ‖ hash_hoja)` y `reveal` es
/// `C = H("Quantic/commit" ‖ txid_reveal ‖ hash_hoja)`. Codificación: `valor ‖ commitment`, y
/// solo si el valor es 0, `‖ C` (48 B fijos). Decodificada, `reveal` es `Some` si y solo si el
/// valor es 0; [`TxOut::is_well_formed`] lo comprueba en salidas armadas a mano.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxOut {
    /// Valor en quanta.
    pub value: Amount,
    /// Raíz Merkle SHA3-384 de las hojas de gasto (ver `quantic-script`), o la clave del commit
    /// si el valor es 0.
    pub commitment: Hash48,
    /// `C` del commit; solo en salidas de valor 0.
    pub reveal: Option<Hash48>,
}

impl TxOut {
    /// Salida de pago.
    pub fn pay(value: Amount, commitment: Hash48) -> Self {
        Self {
            value,
            commitment,
            reveal: None,
        }
    }

    /// Salida de commit (valor 0).
    pub fn commit(key: Hash48, c: Hash48) -> Self {
        Self {
            value: Amount::ZERO,
            commitment: key,
            reveal: Some(c),
        }
    }

    /// ¿Es un commit?
    pub fn is_commit(&self) -> bool {
        self.value == Amount::ZERO
    }

    /// `reveal` presente si y solo si el valor es 0 (si no, la codificación lo perdería).
    pub fn is_well_formed(&self) -> bool {
        self.is_commit() == self.reveal.is_some()
    }
}

/// Transacción.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    /// Versión (1 al lanzamiento).
    pub version: u32,
    /// Entradas.
    pub inputs: Vec<TxIn>,
    /// Salidas.
    pub outputs: Vec<TxOut>,
    /// Bloqueo absoluto por altura o tiempo.
    pub lock_time: u32,
}

impl Transaction {
    /// ¿Es coinbase? (una sola entrada nula)
    pub fn is_coinbase(&self) -> bool {
        self.inputs.len() == 1 && self.inputs.first().is_some_and(|i| i.prevout.is_null())
    }
    /// Serialización sin testigos (base del txid).
    pub fn encode_without_witness(&self, out: &mut Vec<u8>) {
        self.version.encode(out);
        write_varint(out, self.inputs.len() as u64);
        for i in &self.inputs {
            i.prevout.encode(out);
            i.sequence.encode(out);
        }
        self.outputs.encode(out);
        self.lock_time.encode(out);
    }
    /// Bytes sin testigos.
    pub fn base_bytes(&self) -> Vec<u8> {
        let mut v = Vec::new();
        self.encode_without_witness(&mut v);
        v
    }
    /// Tamaño virtual para tarifas: bytes base + testigo/4 (las firmas pesan 1/4).
    pub fn vsize(&self) -> usize {
        let base = self.base_bytes().len();
        let wit: usize = self.inputs.iter().map(|i| i.witness.encoded_len()).sum();
        base + wit.div_ceil(4)
    }
}

impl Encodable for OutPoint {
    fn encode(&self, out: &mut Vec<u8>) {
        self.txid.encode(out);
        self.vout.encode(out);
    }
}
impl Decodable for OutPoint {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            txid: Hash48::decode(r)?,
            vout: u32::decode(r)?,
        })
    }
}
impl Encodable for Witness {
    fn encode(&self, out: &mut Vec<u8>) {
        write_varint(out, self.0.len() as u64);
        for item in &self.0 {
            write_bytes(out, item);
        }
    }
}
impl Decodable for Witness {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let n = r.len_prefix(MAX_WITNESS_ITEMS)?;
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            items.push(r.bytes(MAX_WITNESS_ITEM_BYTES)?);
        }
        Ok(Self(items))
    }
}
impl Encodable for TxOut {
    fn encode(&self, out: &mut Vec<u8>) {
        self.value.encode(out);
        self.commitment.encode(out);
        if self.is_commit() {
            self.reveal.unwrap_or(Hash48::ZERO).encode(out);
        }
    }
}
impl Decodable for TxOut {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let value = Amount::decode(r)?;
        let commitment = Hash48::decode(r)?;
        let reveal = if value == Amount::ZERO {
            Some(Hash48::decode(r)?)
        } else {
            None
        };
        Ok(Self {
            value,
            commitment,
            reveal,
        })
    }
}

/// Formato completo: versión | entradas (sin testigo) | salidas | lock_time | testigos.
/// El testigo va al final, en el mismo orden que las entradas, para que el txid
/// sea un prefijo y no dependa de las firmas.
impl Encodable for Transaction {
    fn encode(&self, out: &mut Vec<u8>) {
        self.encode_without_witness(out);
        for i in &self.inputs {
            i.witness.encode(out);
        }
    }
}
impl Decodable for Transaction {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let version = u32::decode(r)?;
        let n_in = r.len_prefix(100_000)?;
        let mut inputs = Vec::with_capacity(n_in.min(1024));
        for _ in 0..n_in {
            inputs.push(TxIn {
                prevout: OutPoint::decode(r)?,
                sequence: u32::decode(r)?,
                witness: Witness::default(),
            });
        }
        let outputs = Vec::<TxOut>::decode(r)?;
        let lock_time = u32::decode(r)?;
        for i in &mut inputs {
            i.witness = Witness::decode(r)?;
        }
        Ok(Self {
            version,
            inputs,
            outputs,
            lock_time,
        })
    }
}
