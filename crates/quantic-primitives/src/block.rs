//! Encabezado, bloque y prueba de trabajo auxiliar (minería fusionada con Bitcoin).
use crate::{
    Hash32, Hash48, Transaction,
    encode::{Decodable, DecodeError, Encodable, Reader, write_bytes},
};

/// Encabezado de bloque de Quantic (152 bytes sin AuxPoW).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockHeader {
    /// Versión y bits de señalización de soft forks.
    pub version: u32,
    /// Id (SHA3-384) del bloque anterior.
    pub prev_block: Hash48,
    /// Raíz Merkle SHA3-384 de los txid.
    pub merkle_root: Hash48,
    /// Raíz Merkle SHA3-384 de los wtxid (compromete testigos).
    pub witness_root: Hash48,
    /// Segundos Unix.
    pub time: u64,
    /// Objetivo de dificultad compacto (formato `nBits` de Bitcoin).
    pub bits: u32,
    /// Nonce para minería independiente (0 si el bloque llega por AuxPoW).
    pub nonce: u32,
}

impl Encodable for BlockHeader {
    fn encode(&self, out: &mut Vec<u8>) {
        self.version.encode(out);
        self.prev_block.encode(out);
        self.merkle_root.encode(out);
        self.witness_root.encode(out);
        self.time.encode(out);
        self.bits.encode(out);
        self.nonce.encode(out);
    }
}
impl Decodable for BlockHeader {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            version: u32::decode(r)?,
            prev_block: Hash48::decode(r)?,
            merkle_root: Hash48::decode(r)?,
            witness_root: Hash48::decode(r)?,
            time: u64::decode(r)?,
            bits: u32::decode(r)?,
            nonce: u32::decode(r)?,
        })
    }
}

/// Prueba de trabajo auxiliar: demuestra que un encabezado de Bitcoin con trabajo
/// suficiente compromete el id de este bloque en su coinbase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuxPow {
    /// Coinbase de Bitcoin serializada **sin** testigo (para recalcular su txid).
    pub parent_coinbase: Vec<u8>,
    /// Rama Merkle de la coinbase hasta la raíz del bloque de Bitcoin (siempre índice 0).
    pub coinbase_branch: Vec<Hash32>,
    /// Encabezado de Bitcoin de 80 bytes.
    pub parent_header: [u8; 80],
}

/// Tope de la coinbase padre. Regla de consenso (C5): la AuxPoW no cuenta en el tamaño del
/// bloque, así que tiene los suyos. Se exigen al decodificar y al validar.
pub const MAX_PARENT_COINBASE: u64 = 100_000;

/// Tope de niveles de la rama de Merkle de la coinbase padre (regla de consenso, C5).
pub const MAX_COINBASE_BRANCH: u64 = 32;

/// Lo que mide como mucho una AuxPoW serializada: coinbase con su largo (5 bytes), rama con el
/// suyo (1 byte) y encabezado de Bitcoin.
pub const MAX_AUXPOW_BYTES: u64 = 5 + MAX_PARENT_COINBASE + 1 + 32 * MAX_COINBASE_BRANCH + 80;

impl Encodable for AuxPow {
    fn encode(&self, out: &mut Vec<u8>) {
        write_bytes(out, &self.parent_coinbase);
        self.coinbase_branch.encode(out);
        out.extend_from_slice(&self.parent_header);
    }
}
impl Decodable for AuxPow {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let parent_coinbase = r.bytes(MAX_PARENT_COINBASE)?;
        // El tope se mira antes de leer la rama, no después.
        let niveles = r.len_prefix(MAX_COINBASE_BRANCH)?;
        let coinbase_branch = (0..niveles)
            .map(|_| Hash32::decode(r))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            parent_coinbase,
            coinbase_branch,
            parent_header: r.array()?,
        })
    }
}

/// Bloque completo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// Encabezado.
    pub header: BlockHeader,
    /// Prueba auxiliar; `None` si se minó de forma independiente.
    pub aux_pow: Option<AuxPow>,
    /// Transacciones; la primera es la coinbase.
    pub txs: Vec<Transaction>,
}

impl Encodable for Block {
    fn encode(&self, out: &mut Vec<u8>) {
        self.header.encode(out);
        match &self.aux_pow {
            None => out.push(0),
            Some(a) => {
                out.push(1);
                a.encode(out);
            }
        }
        self.txs.encode(out);
    }
}
impl Decodable for Block {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let header = BlockHeader::decode(r)?;
        let aux_pow = match u8::decode(r)? {
            0 => None,
            1 => Some(AuxPow::decode(r)?),
            _ => return Err(DecodeError::Invalid("marcador AuxPoW")),
        };
        Ok(Self {
            header,
            aux_pow,
            txs: Vec::decode(r)?,
        })
    }
}
