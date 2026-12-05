//! Mensajes del protocolo. Cada trama descifrada = tipo (1 B) ‖ carga canónica.
use quantic_primitives::{
    Block, BlockHeader, Decodable, DecodeError, Encodable, Hash48, Transaction,
    encode::{Reader, write_varint},
};

/// Versión del protocolo.
pub const PROTOCOL_VERSION: u32 = 1;

/// Tipo de inventario.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvKind {
    /// Transacción (por wtxid).
    Tx = 1,
    /// Bloque.
    Block = 2,
}

/// Mensajes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// Presentación.
    Version {
        /// Versión del protocolo.
        version: u32,
        /// Bits de servicios (1 = nodo completo).
        services: u64,
        /// Altura de la punta.
        height: u64,
        /// Nonce para detectar autoconexiones.
        nonce: u64,
    },
    /// Confirmación de versión.
    Verack,
    /// Latido.
    Ping(u64),
    /// Respuesta al latido.
    Pong(u64),
    /// Anuncio de objetos.
    Inv(Vec<(InvKind, Hash48)>),
    /// Pedido de objetos.
    GetData(Vec<(InvKind, Hash48)>),
    /// Localizador de bloques para sincronizar encabezados.
    GetHeaders(Vec<Hash48>),
    /// Encabezados (máx. 2000).
    Headers(Vec<BlockHeader>),
    /// Bloque completo.
    Block(Box<Block>),
    /// Transacción.
    Tx(Box<Transaction>),
    /// Bloque compacto (obligatorio): encabezado + ids cortos de 8 B + tx que el par no tendría.
    CmpctBlock(Vec<u8>),
    /// Checkpoint firmado (se reenvía tal cual).
    Checkpoint(Vec<u8>),
}

impl Message {
    fn tag(&self) -> u8 {
        match self {
            Message::Version { .. } => 0,
            Message::Verack => 1,
            Message::Ping(_) => 2,
            Message::Pong(_) => 3,
            Message::Inv(_) => 4,
            Message::GetData(_) => 5,
            Message::GetHeaders(_) => 6,
            Message::Headers(_) => 7,
            Message::Block(_) => 8,
            Message::Tx(_) => 9,
            Message::CmpctBlock(_) => 10,
            Message::Checkpoint(_) => 11,
        }
    }

    /// Serializa.
    pub fn encode(&self) -> Vec<u8> {
        let mut o = vec![self.tag()];
        match self {
            Message::Version {
                version,
                services,
                height,
                nonce,
            } => {
                version.encode(&mut o);
                services.encode(&mut o);
                height.encode(&mut o);
                nonce.encode(&mut o);
            }
            Message::Verack => {}
            Message::Ping(n) | Message::Pong(n) => n.encode(&mut o),
            Message::Inv(v) | Message::GetData(v) => {
                write_varint(&mut o, v.len() as u64);
                for (k, h) in v {
                    o.push(*k as u8);
                    h.encode(&mut o);
                }
            }
            Message::GetHeaders(v) => v.encode(&mut o),
            Message::Headers(v) => v.encode(&mut o),
            Message::Block(b) => b.encode(&mut o),
            Message::Tx(t) => t.encode(&mut o),
            Message::CmpctBlock(b) | Message::Checkpoint(b) => o.extend_from_slice(b),
        }
        o
    }

    /// Deserializa con topes por tipo.
    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let (&tag, rest) = b.split_first().ok_or(DecodeError::UnexpectedEof)?;
        let mut r = Reader::new(rest);
        let inv = |r: &mut Reader<'_>| -> Result<Vec<(InvKind, Hash48)>, DecodeError> {
            let n = r.len_prefix(50_000)?;
            (0..n)
                .map(|_| {
                    let k = match u8::decode(r)? {
                        1 => InvKind::Tx,
                        2 => InvKind::Block,
                        _ => return Err(DecodeError::Invalid("inv")),
                    };
                    Ok((k, Hash48::decode(r)?))
                })
                .collect()
        };
        let m = match tag {
            0 => Message::Version {
                version: u32::decode(&mut r)?,
                services: u64::decode(&mut r)?,
                height: u64::decode(&mut r)?,
                nonce: u64::decode(&mut r)?,
            },
            1 => Message::Verack,
            2 => Message::Ping(u64::decode(&mut r)?),
            3 => Message::Pong(u64::decode(&mut r)?),
            4 => Message::Inv(inv(&mut r)?),
            5 => Message::GetData(inv(&mut r)?),
            6 => Message::GetHeaders(Vec::decode(&mut r)?),
            7 => {
                let h = Vec::<BlockHeader>::decode(&mut r)?;
                if h.len() > 2000 {
                    return Err(DecodeError::TooLong(h.len() as u64));
                }
                Message::Headers(h)
            }
            8 => Message::Block(Box::new(Block::decode(&mut r)?)),
            9 => Message::Tx(Box::new(Transaction::decode(&mut r)?)),
            10 => return Ok(Message::CmpctBlock(rest.to_vec())),
            11 => return Ok(Message::Checkpoint(rest.to_vec())),
            _ => return Err(DecodeError::Invalid("tipo de mensaje")),
        };
        if !r.is_empty() {
            return Err(DecodeError::TrailingBytes);
        }
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_y_vuelta() {
        for m in [
            Message::Version {
                version: 1,
                services: 1,
                height: 42,
                nonce: 7,
            },
            Message::Ping(9),
            Message::Inv(vec![(InvKind::Block, Hash48([1; 48]))]),
        ] {
            assert_eq!(Message::decode(&m.encode()).unwrap(), m);
        }
    }
}
