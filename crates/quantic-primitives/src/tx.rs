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
/// Primera versión de transacción que serializa extensiones (L2-5).
pub const EXTENSIONS_MIN_VERSION: u32 = 2;
/// Tope de extensiones por transacción.
pub const MAX_EXTENSIONS: u64 = 8;
/// Tope de bytes de datos sumando todas las extensiones de una transacción.
pub const MAX_EXTENSION_BYTES: usize = 4096;
/// Clase de extensión 0x0002, «compromiso L2» (QIP-0003): 32 B, el hash de un encabezado de
/// lote de una L2. Es un número del registro (`docs/qip/0002-extensiones.md`), no una regla:
/// el consenso la ignora como a cualquier clase; solo la política de la mempool la reconoce.
pub const EXT_COMPROMISO_L2: u16 = 0x0002;
/// Largo exacto de los datos de [`EXT_COMPROMISO_L2`].
pub const COMPROMISO_L2_BYTES: usize = 32;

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
/// `commitment` es la clave `H("QTC-COMMIT-KEY-v1" ‖ hash_hoja)` y `reveal` es
/// `C = H("QTC-COMMIT-v1" ‖ txid_reveal ‖ hash_hoja)`. Codificación: `valor ‖ commitment`, y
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

/// Extensión de una transacción (L2-5). Las clases las asignan QIPs; el consenso de hoy no
/// interpreta ninguna, pero todas van en el txid y pesan completas (sin el descuento del
/// testigo) en vsize y en el tamaño del bloque.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    /// Clase (≠ 0). Ver `docs/qip/0002-extensiones.md`.
    pub kind: u16,
    /// Datos.
    pub data: Vec<u8>,
}

impl Extension {
    /// Extensión «compromiso L2» ([`EXT_COMPROMISO_L2`]) con la raíz `raiz`.
    pub fn compromiso_l2(raiz: [u8; COMPROMISO_L2_BYTES]) -> Self {
        Self {
            kind: EXT_COMPROMISO_L2,
            data: raiz.to_vec(),
        }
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
    /// Extensiones (solo con `version ≥ 2`; con `version` 1 tiene que estar vacío).
    pub extensions: Vec<Extension>,
}

impl Transaction {
    /// ¿Es coinbase? (una sola entrada nula)
    pub fn is_coinbase(&self) -> bool {
        self.inputs.len() == 1 && self.inputs.first().is_some_and(|i| i.prevout.is_null())
    }
    /// Serialización sin testigos (base del txid). Con `version ≥ 2`, las extensiones van
    /// después de `lock_time`; con `version` 1 la codificación es la de siempre.
    pub fn encode_without_witness(&self, out: &mut Vec<u8>) {
        self.version.encode(out);
        write_varint(out, self.inputs.len() as u64);
        for i in &self.inputs {
            i.prevout.encode(out);
            i.sequence.encode(out);
        }
        self.outputs.encode(out);
        self.lock_time.encode(out);
        if self.version >= EXTENSIONS_MIN_VERSION {
            write_varint(out, self.extensions.len() as u64);
            for e in &self.extensions {
                e.kind.encode(out);
                write_bytes(out, &e.data);
            }
        }
    }
    /// ¿Extensiones válidas? Con `version` 1, ninguna (la codificación las perdería). Con
    /// `version ≥ 2`: como mucho [`MAX_EXTENSIONS`], `kind` ≠ 0 y estrictamente creciente, y
    /// ≤ [`MAX_EXTENSION_BYTES`] de datos en total.
    pub fn extensions_well_formed(&self) -> bool {
        if self.version < EXTENSIONS_MIN_VERSION {
            return self.extensions.is_empty();
        }
        if self.extensions.len() as u64 > MAX_EXTENSIONS {
            return false;
        }
        let mut prev = 0u16;
        let mut total = 0usize;
        for e in &self.extensions {
            if e.kind <= prev {
                return false;
            }
            prev = e.kind;
            total = total.saturating_add(e.data.len());
        }
        total <= MAX_EXTENSION_BYTES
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

/// Formato completo: versión | entradas (sin testigo) | salidas | lock_time | [extensiones si
/// versión ≥ 2] | testigos.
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
        let mut extensions = Vec::new();
        if version >= EXTENSIONS_MIN_VERSION {
            let n = r.len_prefix(MAX_EXTENSIONS)?;
            for _ in 0..n {
                extensions.push(Extension {
                    kind: u16::decode(r)?,
                    data: r.bytes(MAX_EXTENSION_BYTES as u64)?,
                });
            }
        }
        for i in &mut inputs {
            i.witness = Witness::decode(r)?;
        }
        let tx = Self {
            version,
            inputs,
            outputs,
            lock_time,
            extensions,
        };
        if !tx.extensions_well_formed() {
            return Err(DecodeError::Invalid("extensiones"));
        }
        Ok(tx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un elemento de testigo mide como mucho 32 768 B. El largo se mira antes de leer los datos.
    #[test]
    fn tope_de_bytes_por_elemento_de_testigo() {
        let justo = Witness(vec![vec![7; 32_768]]);
        assert_eq!(Witness::from_bytes(&justo.to_bytes()), Ok(justo));
        let pasado = Witness(vec![vec![7; 32_769]]).to_bytes();
        for b in [&pasado[..], &pasado[..4]] {
            assert_eq!(Witness::from_bytes(b), Err(DecodeError::TooLong(32_769)));
        }
    }

    fn tx(version: u32, extensions: Vec<Extension>) -> Transaction {
        Transaction {
            version,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: Hash48([1; 48]),
                    vout: 3,
                },
                sequence: 7,
                witness: Witness(vec![vec![9; 100]]),
            }],
            outputs: vec![TxOut::pay(Amount(5), Hash48([2; 48]))],
            lock_time: 11,
            extensions,
        }
    }

    fn ext(kind: u16, len: usize) -> Extension {
        Extension {
            kind,
            data: vec![0xAB; len],
        }
    }

    #[test]
    fn version_1_codifica_como_siempre() {
        let t = tx(1, vec![]);
        let mut legacy = Vec::new();
        1u32.encode(&mut legacy);
        write_varint(&mut legacy, 1);
        t.inputs[0].prevout.encode(&mut legacy);
        7u32.encode(&mut legacy);
        t.outputs.encode(&mut legacy);
        11u32.encode(&mut legacy);
        assert_eq!(t.base_bytes(), legacy);
        assert_eq!(Transaction::from_bytes(&t.to_bytes()).unwrap(), t);
    }

    #[test]
    fn version_2_sin_extensiones_lleva_el_contador() {
        let t = tx(2, vec![]);
        let mut v1 = t.clone();
        v1.version = 1;
        assert_eq!(t.base_bytes().len(), v1.base_bytes().len() + 1);
        assert_eq!(Transaction::from_bytes(&t.to_bytes()).unwrap(), t);
    }

    #[test]
    fn ida_y_vuelta_con_extensiones() {
        let t = tx(2, vec![ext(1, 0), ext(7, 10), ext(0xFFFF, 4086)]);
        assert!(t.extensions_well_formed());
        let b = t.to_bytes();
        assert_eq!(Transaction::from_bytes(&b).unwrap(), t);
        // Versiones futuras también las llevan.
        let t = tx(77, vec![ext(3, 5)]);
        assert_eq!(Transaction::from_bytes(&t.to_bytes()).unwrap(), t);
    }

    #[test]
    fn las_extensiones_pesan_completas() {
        let sin = tx(2, vec![]);
        let con = tx(2, vec![ext(5, 1000)]);
        // 2 (kind) + 3 (varint de 1000) + 1000, sin descuento de testigo.
        assert_eq!(con.vsize() - sin.vsize(), 1005);
        assert_eq!(con.base_bytes().len() - sin.base_bytes().len(), 1005);
    }

    #[test]
    fn topes_de_extensiones() {
        let bien: Vec<Extension> = (1..=8).map(|k| ext(k, 512)).collect();
        assert!(tx(2, bien.clone()).extensions_well_formed());
        assert!(Transaction::from_bytes(&tx(2, bien.clone()).to_bytes()).is_ok());
        let malos: Vec<(&str, Transaction)> = vec![
            ("9 extensiones", tx(2, (1..=9).map(|k| ext(k, 0)).collect())),
            ("kind 0", tx(2, vec![ext(0, 1)])),
            ("kind repetido", tx(2, vec![ext(4, 1), ext(4, 1)])),
            ("kind decreciente", tx(2, vec![ext(5, 1), ext(4, 1)])),
            ("4097 bytes", tx(2, vec![ext(1, 4000), ext(2, 97)])),
            ("4097 en una", tx(2, vec![ext(1, 4097)])),
            ("versión 1 con extensión", tx(1, vec![ext(1, 1)])),
        ];
        for (qué, t) in malos {
            assert!(!t.extensions_well_formed(), "{qué}");
            if t.version >= EXTENSIONS_MIN_VERSION {
                assert!(Transaction::from_bytes(&t.to_bytes()).is_err(), "{qué}");
            }
        }
        // Una versión 1 con extensiones en memoria se codifica sin ellas: otro txid.
        let t = tx(1, vec![ext(1, 1)]);
        assert_eq!(t.base_bytes(), tx(1, vec![]).base_bytes());
    }

    #[test]
    fn decodificar_no_reserva_de_mas() {
        // Contador de extensiones enorme: falla sin reservar.
        let mut b = tx(2, vec![]).base_bytes();
        b.pop();
        write_varint(&mut b, u64::MAX);
        assert!(Transaction::from_bytes(&b).is_err());
    }

    proptest::proptest! {
        #[test]
        fn ida_y_vuelta_aleatoria(
            version in 0u32..5,
            kinds in proptest::collection::btree_set(1u16.., 0..9),
            lens in proptest::collection::vec(0usize..600, 9),
        ) {
            let exts: Vec<Extension> = if version >= 2 {
                kinds.iter().zip(&lens).map(|(k, l)| ext(*k, *l)).collect()
            } else {
                Vec::new()
            };
            let t = tx(version, exts);
            let b = t.to_bytes();
            match Transaction::from_bytes(&b) {
                Ok(d) => {
                    proptest::prop_assert!(t.extensions_well_formed());
                    proptest::prop_assert_eq!(d, t);
                }
                Err(_) => proptest::prop_assert!(!t.extensions_well_formed()),
            }
        }
    }
}
