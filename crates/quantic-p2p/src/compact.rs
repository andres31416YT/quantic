//! Bloques compactos (M0-3, al estilo BIP152; obligatorios desde el protocolo 4).
//!
//! Un bloque viaja como encabezado + AuxPoW + un id corto de 8 B por transacción + las tx que
//! el par seguramente no tiene (siempre la coinbase). El receptor lo arma con su mempool y
//! pide con `getblocktxn` solo lo que le falta.
//!
//! **Ids cortos.** `k = SHA3-384("QTC-CMPCT-v1" ‖ encabezado ‖ nonce)`; `k0`, `k1` = los
//! primeros 16 bytes (little-endian); id corto = SipHash-2-4(`k0`, `k1`, wtxid). El `nonce` lo
//! elige al azar quien envía, así que un atacante no puede fabricar choques para todos los
//! pares a la vez; un choque solo cuesta pedir el bloque completo.
//!
//! **Datos hostiles.** Topes antes de reservar memoria ([`MAX_BLOCK_TXS`]); índices de las tx
//! incluidas y de `getblocktxn` estrictamente crecientes y dentro del bloque.
use quantic_crypto::hash::tagged;
use quantic_primitives::{
    AuxPow, BlockHeader, Decodable, DecodeError, Encodable, Hash48, Transaction,
    encode::{Reader, write_varint},
};

/// Etiqueta de dominio de la llave de los ids cortos.
pub const SHORT_ID_TAG: &str = "QTC-CMPCT-v1";
/// Tope de transacciones de un bloque compacto o de `getblocktxn`/`blocktxn`: un bloque cabe
/// en [`crate::MAX_MESSAGE_BYTES`] y ninguna tx ocupa menos de 60 bytes.
pub const MAX_BLOCK_TXS: usize = crate::MAX_MESSAGE_BYTES / 60;

/// SipHash-2-4 de `data` con la llave (`k0`, `k1`).
pub fn siphash24(k0: u64, k1: u64, data: &[u8]) -> u64 {
    let mut v0 = 0x736f_6d65_7073_6575 ^ k0;
    let mut v1 = 0x646f_7261_6e64_6f6d ^ k1;
    let mut v2 = 0x6c79_6765_6e65_7261 ^ k0;
    let mut v3 = 0x7465_6462_7974_6573 ^ k1;
    let round = |v0: &mut u64, v1: &mut u64, v2: &mut u64, v3: &mut u64| {
        *v0 = v0.wrapping_add(*v1);
        *v1 = v1.rotate_left(13) ^ *v0;
        *v0 = v0.rotate_left(32);
        *v2 = v2.wrapping_add(*v3);
        *v3 = v3.rotate_left(16) ^ *v2;
        *v0 = v0.wrapping_add(*v3);
        *v3 = v3.rotate_left(21) ^ *v0;
        *v2 = v2.wrapping_add(*v1);
        *v1 = v1.rotate_left(17) ^ *v2;
        *v2 = v2.rotate_left(32);
    };
    let mut chunks = data.chunks_exact(8);
    for c in &mut chunks {
        let mut w = [0u8; 8];
        w.copy_from_slice(c);
        let m = u64::from_le_bytes(w);
        v3 ^= m;
        round(&mut v0, &mut v1, &mut v2, &mut v3);
        round(&mut v0, &mut v1, &mut v2, &mut v3);
        v0 ^= m;
    }
    let rest = chunks.remainder();
    let mut last = [0u8; 8];
    last[..rest.len()].copy_from_slice(rest);
    last[7] = data.len() as u8;
    let m = u64::from_le_bytes(last);
    v3 ^= m;
    round(&mut v0, &mut v1, &mut v2, &mut v3);
    round(&mut v0, &mut v1, &mut v2, &mut v3);
    v0 ^= m;
    v2 ^= 0xff;
    for _ in 0..4 {
        round(&mut v0, &mut v1, &mut v2, &mut v3);
    }
    v0 ^ v1 ^ v2 ^ v3
}

/// Llave de los ids cortos de un bloque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortIdKey(u64, u64);

impl ShortIdKey {
    /// Llave para `header` y `nonce`.
    pub fn new(header: &BlockHeader, nonce: u64) -> Self {
        let mut h = Vec::new();
        header.encode(&mut h);
        let k = tagged(SHORT_ID_TAG, &[&h, &nonce.to_le_bytes()]);
        let mut a = [0u8; 8];
        let mut b = [0u8; 8];
        a.copy_from_slice(&k.0[..8]);
        b.copy_from_slice(&k.0[8..16]);
        Self(u64::from_le_bytes(a), u64::from_le_bytes(b))
    }

    /// Id corto de un wtxid.
    pub fn short_id(&self, wtxid: &Hash48) -> u64 {
        siphash24(self.0, self.1, &wtxid.0)
    }
}

/// Bloque compacto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompactBlock {
    /// Encabezado.
    pub header: BlockHeader,
    /// AuxPoW, si el bloque se minó en fusión.
    pub aux_pow: Option<AuxPow>,
    /// Nonce de la llave de los ids cortos.
    pub nonce: u64,
    /// Ids cortos de las tx no incluidas, en el orden del bloque.
    pub short_ids: Vec<u64>,
    /// Tx incluidas: (índice en el bloque, tx), índices estrictamente crecientes.
    pub prefilled: Vec<(u32, Transaction)>,
}

impl CompactBlock {
    /// Cantidad de transacciones del bloque.
    pub fn tx_count(&self) -> usize {
        self.short_ids.len() + self.prefilled.len()
    }

    /// Serializa.
    pub fn encode(&self, o: &mut Vec<u8>) {
        self.header.encode(o);
        match &self.aux_pow {
            None => o.push(0),
            Some(a) => {
                o.push(1);
                a.encode(o);
            }
        }
        self.nonce.encode(o);
        write_varint(o, self.short_ids.len() as u64);
        for s in &self.short_ids {
            s.encode(o);
        }
        write_varint(o, self.prefilled.len() as u64);
        for (i, tx) in &self.prefilled {
            write_varint(o, u64::from(*i));
            tx.encode(o);
        }
    }

    /// Deserializa con topes: a lo sumo [`MAX_BLOCK_TXS`] tx en total, índices de las tx
    /// incluidas estrictamente crecientes y menores que el total.
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let header = BlockHeader::decode(r)?;
        let aux_pow = match u8::decode(r)? {
            0 => None,
            1 => Some(AuxPow::decode(r)?),
            _ => return Err(DecodeError::Invalid("auxpow")),
        };
        let nonce = u64::decode(r)?;
        let n = r.len_prefix(MAX_BLOCK_TXS as u64)?;
        // Cada id ocupa 8 bytes: se comprueba que estén antes de reservar.
        if r.remaining() < n.saturating_mul(8) {
            return Err(DecodeError::UnexpectedEof);
        }
        let short_ids = (0..n)
            .map(|_| u64::decode(r))
            .collect::<Result<Vec<_>, _>>()?;
        let p = r.len_prefix((MAX_BLOCK_TXS - n) as u64)?;
        let total = n + p;
        let mut prefilled = Vec::with_capacity(p.min(1_024));
        let mut last: Option<u64> = None;
        for _ in 0..p {
            let i = r.varint()?;
            if i >= total as u64 || last.is_some_and(|l| i <= l) {
                return Err(DecodeError::Invalid("índice de tx incluida"));
            }
            last = Some(i);
            prefilled.push((i as u32, Transaction::decode(r)?));
        }
        Ok(Self {
            header,
            aux_pow,
            nonce,
            short_ids,
            prefilled,
        })
    }
}

/// Pedido de las tx que faltan para armar un bloque compacto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GetBlockTxn {
    /// Bloque.
    pub block: Hash48,
    /// Índices en el bloque, estrictamente crecientes.
    pub indexes: Vec<u32>,
}

impl GetBlockTxn {
    /// Serializa.
    pub fn encode(&self, o: &mut Vec<u8>) {
        self.block.encode(o);
        write_varint(o, self.indexes.len() as u64);
        for i in &self.indexes {
            write_varint(o, u64::from(*i));
        }
    }

    /// Deserializa: ≤ [`MAX_BLOCK_TXS`] índices, estrictamente crecientes y < [`MAX_BLOCK_TXS`].
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let block = Hash48::decode(r)?;
        let n = r.len_prefix(MAX_BLOCK_TXS as u64)?;
        if r.remaining() < n {
            return Err(DecodeError::UnexpectedEof);
        }
        let mut indexes = Vec::with_capacity(n);
        let mut last: Option<u64> = None;
        for _ in 0..n {
            let i = r.varint()?;
            if i >= MAX_BLOCK_TXS as u64 || last.is_some_and(|l| i <= l) {
                return Err(DecodeError::Invalid("índice de getblocktxn"));
            }
            last = Some(i);
            indexes.push(i as u32);
        }
        Ok(Self { block, indexes })
    }
}

/// Las tx pedidas con `getblocktxn`, en el mismo orden.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockTxn {
    /// Bloque.
    pub block: Hash48,
    /// Transacciones.
    pub txs: Vec<Transaction>,
}

impl BlockTxn {
    /// Serializa.
    pub fn encode(&self, o: &mut Vec<u8>) {
        self.block.encode(o);
        write_varint(o, self.txs.len() as u64);
        for t in &self.txs {
            t.encode(o);
        }
    }

    /// Deserializa: ≤ [`MAX_BLOCK_TXS`] tx.
    pub fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let block = Hash48::decode(r)?;
        let n = r.len_prefix(MAX_BLOCK_TXS as u64)?;
        let mut txs = Vec::with_capacity(n.min(1_024));
        for _ in 0..n {
            txs.push(Transaction::decode(r)?);
        }
        Ok(Self { block, txs })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Vector de referencia de SipHash-2-4 (Aumasson y Bernstein, apéndice A): llave
    /// 00..0f, mensaje 00..0e (15 bytes).
    #[test]
    fn siphash_vector_de_referencia() {
        let k0 = u64::from_le_bytes([0, 1, 2, 3, 4, 5, 6, 7]);
        let k1 = u64::from_le_bytes([8, 9, 10, 11, 12, 13, 14, 15]);
        let m: Vec<u8> = (0..15).collect();
        assert_eq!(siphash24(k0, k1, &m), 0xa129_ca61_49be_45e5);
        // Mensaje vacío (primer vector de la tabla de la implementación de referencia).
        assert_eq!(siphash24(k0, k1, &[]), 0x726f_db47_dd0e_0e31);
    }

    fn header() -> BlockHeader {
        BlockHeader {
            version: 1,
            prev_block: Hash48([1; 48]),
            merkle_root: Hash48([2; 48]),
            witness_root: Hash48([3; 48]),
            time: 7,
            bits: 0x207f_ffff,
            nonce: 9,
        }
    }

    #[test]
    fn la_llave_depende_del_nonce_y_del_encabezado() {
        let a = ShortIdKey::new(&header(), 1);
        assert_ne!(a, ShortIdKey::new(&header(), 2));
        let mut h = header();
        h.nonce = 10;
        assert_ne!(a, ShortIdKey::new(&h, 1));
        let w = Hash48([5; 48]);
        assert_eq!(a.short_id(&w), ShortIdKey::new(&header(), 1).short_id(&w));
    }

    fn rt<T: PartialEq + std::fmt::Debug>(
        v: &T,
        enc: impl Fn(&T, &mut Vec<u8>),
        dec: impl Fn(&mut Reader<'_>) -> Result<T, DecodeError>,
    ) {
        let mut b = Vec::new();
        enc(v, &mut b);
        let mut r = Reader::new(&b);
        assert_eq!(&dec(&mut r).unwrap(), v);
        assert!(r.is_empty());
    }

    #[test]
    fn indices_desordenados_o_fuera_del_bloque_se_rechazan() {
        let tx = Transaction {
            version: 1,
            inputs: vec![],
            outputs: vec![],
            lock_time: 0,
            extensions: Vec::new(),
        };
        let mut cb = CompactBlock {
            header: header(),
            aux_pow: None,
            nonce: 3,
            short_ids: vec![1, 2],
            prefilled: vec![(0, tx.clone()), (3, tx.clone())],
        };
        rt(&cb, CompactBlock::encode, CompactBlock::decode);
        for bad in [
            vec![(1, tx.clone()), (1, tx.clone())],
            vec![(4, tx.clone())],
        ] {
            cb.prefilled = bad;
            let mut b = Vec::new();
            cb.encode(&mut b);
            assert!(CompactBlock::decode(&mut Reader::new(&b)).is_err());
        }
        let g = GetBlockTxn {
            block: Hash48([7; 48]),
            indexes: vec![1, 5, 9],
        };
        rt(&g, GetBlockTxn::encode, GetBlockTxn::decode);
        let mut b = Vec::new();
        GetBlockTxn {
            block: Hash48([7; 48]),
            indexes: vec![5, 5],
        }
        .encode(&mut b);
        assert!(GetBlockTxn::decode(&mut Reader::new(&b)).is_err());
        rt(
            &BlockTxn {
                block: Hash48([7; 48]),
                txs: vec![tx],
            },
            BlockTxn::encode,
            BlockTxn::decode,
        );
    }

    #[test]
    fn un_total_enorme_no_reserva_memoria() {
        let mut b = Vec::new();
        header().encode(&mut b);
        b.push(0);
        7u64.encode(&mut b);
        write_varint(&mut b, MAX_BLOCK_TXS as u64);
        assert_eq!(
            CompactBlock::decode(&mut Reader::new(&b)),
            Err(DecodeError::UnexpectedEof)
        );
        let mut b = Vec::new();
        header().encode(&mut b);
        b.push(0);
        7u64.encode(&mut b);
        write_varint(&mut b, MAX_BLOCK_TXS as u64 + 1);
        assert!(CompactBlock::decode(&mut Reader::new(&b)).is_err());
    }
}
