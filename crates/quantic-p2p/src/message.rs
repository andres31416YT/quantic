//! Mensajes del protocolo. Cada trama descifrada = tipo (1 B) ‖ carga canónica.
//!
//! Todas las listas se decodifican con su tope ([`crate::MAX_ADDR`], [`crate::MAX_INV`],
//! [`crate::MAX_HEADERS`], [`crate::MAX_LOCATOR`]) **antes** de reservar memoria.
use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use quantic_consensus::checkpoint::Checkpoint;
use quantic_primitives::{
    AuxPow, Block, BlockHeader, Decodable, DecodeError, Encodable, Hash48, Transaction,
    encode::{Reader, write_varint},
};

use crate::{
    MAX_ADDR, MAX_HEADERS, MAX_INV, MAX_LOCATOR,
    compact::{BlockTxn, CompactBlock, GetBlockTxn},
};

/// Versión del protocolo. La 2 agrega `timestamp`, `addr_from` y `relay` a `version`, y los
/// mensajes `getaddr`, `addr`, `notfound` y `sendheaders`. La 3 lleva la AuxPoW en `headers`
/// (sin ella un bloque de minería fusionada no se puede validar solo por su encabezado). La 4
/// hace obligatorios los bloques compactos: `cmpctblock` tipado, `getblocktxn`, `blocktxn` y
/// `getdata` de tipo [`InvKind::CmpctBlock`].
pub const PROTOCOL_VERSION: u32 = 4;
/// Versión mínima aceptada de un par; con menos, se desconecta sin penalizar.
pub const MIN_PEER_PROTO_VERSION: u32 = 4;

/// Encabezado con su prueba de trabajo fusionada, si la tiene.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderEntry {
    /// Encabezado.
    pub header: BlockHeader,
    /// AuxPoW (`None` si se minó de forma independiente).
    pub aux_pow: Option<AuxPow>,
}

impl HeaderEntry {
    fn encode(&self, o: &mut Vec<u8>) {
        self.header.encode(o);
        match &self.aux_pow {
            None => o.push(0),
            Some(a) => {
                o.push(1);
                a.encode(o);
            }
        }
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let header = BlockHeader::decode(r)?;
        let aux_pow = match u8::decode(r)? {
            0 => None,
            1 => Some(AuxPow::decode(r)?),
            _ => return Err(DecodeError::Invalid("auxpow")),
        };
        Ok(Self { header, aux_pow })
    }
}

/// Etiqueta del mensaje `addr` (para distinguir su exceso de tamaño de un mensaje mal formado).
pub const TAG_ADDR: u8 = 13;

/// Dirección anunciada en `addr`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AddrEntry {
    /// Última vez que se vio activa (segundos Unix).
    pub time: u64,
    /// Bits de servicios.
    pub services: u64,
    /// Dirección y puerto.
    pub addr: SocketAddr,
}

/// Codifica una dirección como IPv6 de 16 B (IPv4 va mapeada) más el puerto.
fn encode_sockaddr(a: &SocketAddr, o: &mut Vec<u8>) {
    let v6 = match a.ip() {
        IpAddr::V4(v) => v.to_ipv6_mapped(),
        IpAddr::V6(v) => v,
    };
    o.extend_from_slice(&v6.octets());
    a.port().encode(o);
}

fn decode_sockaddr(r: &mut Reader<'_>) -> Result<SocketAddr, DecodeError> {
    let ip = Ipv6Addr::from(r.array::<16>()?);
    let port = u16::decode(r)?;
    let ip = match ip.to_ipv4_mapped() {
        Some(v4) => IpAddr::V4(v4),
        None => IpAddr::V6(ip),
    };
    Ok(SocketAddr::new(ip, port))
}

fn decode_bool(r: &mut Reader<'_>) -> Result<bool, DecodeError> {
    match u8::decode(r)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(DecodeError::Invalid("booleano")),
    }
}

/// Tipo de inventario.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvKind {
    /// Transacción (por wtxid).
    Tx = 1,
    /// Bloque.
    Block = 2,
    /// Bloque compacto (solo en `getdata`; la respuesta es `cmpctblock`).
    CmpctBlock = 3,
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
        /// Altura de la punta al conectar.
        height: u64,
        /// Reloj del emisor (segundos Unix).
        timestamp: u64,
        /// Dirección con la que el emisor se anuncia.
        addr_from: SocketAddr,
        /// Nonce para detectar autoconexiones.
        nonce: u64,
        /// `false`: el par no quiere que le retransmitamos transacciones (solo bloques).
        relay: bool,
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
    /// Encabezados con su AuxPoW (máx. 2000, y que la trama quepa en `MAX_MESSAGE_BYTES`).
    Headers(Vec<HeaderEntry>),
    /// Bloque completo.
    Block(Box<Block>),
    /// Transacción.
    Tx(Box<Transaction>),
    /// Bloque compacto (obligatorio): encabezado + ids cortos de 8 B + tx que el par no tendría.
    CmpctBlock(Box<CompactBlock>),
    /// Checkpoint firmado (5 de 7 custodios con doble firma). Se reenvía si es nuevo y válido.
    Checkpoint(Box<Checkpoint>),
    /// Pedido de direcciones.
    GetAddr,
    /// Direcciones conocidas (máx. [`MAX_ADDR`]).
    Addr(Vec<AddrEntry>),
    /// Objetos pedidos que no tenemos.
    NotFound(Vec<(InvKind, Hash48)>),
    /// Pide que los bloques nuevos se anuncien con `headers` en vez de `inv`.
    SendHeaders,
    /// Pide las tx que faltan para armar un bloque compacto.
    GetBlockTxn(GetBlockTxn),
    /// Las tx pedidas con `getblocktxn`.
    BlockTxn(BlockTxn),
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
            Message::GetAddr => 12,
            Message::Addr(_) => TAG_ADDR,
            Message::NotFound(_) => 14,
            Message::SendHeaders => 15,
            Message::GetBlockTxn(_) => 16,
            Message::BlockTxn(_) => 17,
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
                timestamp,
                addr_from,
                nonce,
                relay,
            } => {
                version.encode(&mut o);
                services.encode(&mut o);
                height.encode(&mut o);
                timestamp.encode(&mut o);
                encode_sockaddr(addr_from, &mut o);
                nonce.encode(&mut o);
                o.push(u8::from(*relay));
            }
            Message::Verack | Message::GetAddr | Message::SendHeaders => {}
            Message::Ping(n) | Message::Pong(n) => n.encode(&mut o),
            Message::Inv(v) | Message::GetData(v) | Message::NotFound(v) => {
                write_varint(&mut o, v.len() as u64);
                for (k, h) in v {
                    o.push(*k as u8);
                    h.encode(&mut o);
                }
            }
            Message::GetHeaders(v) => v.encode(&mut o),
            Message::Headers(v) => {
                write_varint(&mut o, v.len() as u64);
                for h in v {
                    h.encode(&mut o);
                }
            }
            Message::Block(b) => b.encode(&mut o),
            Message::Tx(t) => t.encode(&mut o),
            Message::CmpctBlock(b) => b.encode(&mut o),
            Message::GetBlockTxn(g) => g.encode(&mut o),
            Message::BlockTxn(b) => b.encode(&mut o),
            Message::Checkpoint(c) => c.encode(&mut o),
            Message::Addr(v) => {
                write_varint(&mut o, v.len() as u64);
                for e in v {
                    e.time.encode(&mut o);
                    e.services.encode(&mut o);
                    encode_sockaddr(&e.addr, &mut o);
                }
            }
        }
        o
    }

    /// Deserializa con topes por tipo.
    pub fn decode(b: &[u8]) -> Result<Self, DecodeError> {
        let (&tag, rest) = b.split_first().ok_or(DecodeError::UnexpectedEof)?;
        let mut r = Reader::new(rest);
        let inv = |r: &mut Reader<'_>| -> Result<Vec<(InvKind, Hash48)>, DecodeError> {
            let n = r.len_prefix(MAX_INV as u64)?;
            (0..n)
                .map(|_| {
                    let k = match u8::decode(r)? {
                        1 => InvKind::Tx,
                        2 => InvKind::Block,
                        3 => InvKind::CmpctBlock,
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
                timestamp: u64::decode(&mut r)?,
                addr_from: decode_sockaddr(&mut r)?,
                nonce: u64::decode(&mut r)?,
                relay: decode_bool(&mut r)?,
            },
            1 => Message::Verack,
            2 => Message::Ping(u64::decode(&mut r)?),
            3 => Message::Pong(u64::decode(&mut r)?),
            4 => Message::Inv(inv(&mut r)?),
            5 => Message::GetData(inv(&mut r)?),
            6 => {
                let n = r.len_prefix(MAX_LOCATOR as u64)?;
                let v = (0..n)
                    .map(|_| Hash48::decode(&mut r))
                    .collect::<Result<_, _>>()?;
                Message::GetHeaders(v)
            }
            7 => {
                let n = r.len_prefix(MAX_HEADERS as u64)?;
                let v = (0..n)
                    .map(|_| HeaderEntry::decode(&mut r))
                    .collect::<Result<_, _>>()?;
                Message::Headers(v)
            }
            8 => Message::Block(Box::new(Block::decode(&mut r)?)),
            9 => Message::Tx(Box::new(Transaction::decode(&mut r)?)),
            10 => Message::CmpctBlock(Box::new(CompactBlock::decode(&mut r)?)),
            11 => Message::Checkpoint(Box::new(Checkpoint::decode(&mut r)?)),
            12 => Message::GetAddr,
            TAG_ADDR => {
                let n = r.len_prefix(MAX_ADDR as u64)?;
                let v = (0..n)
                    .map(|_| {
                        Ok(AddrEntry {
                            time: u64::decode(&mut r)?,
                            services: u64::decode(&mut r)?,
                            addr: decode_sockaddr(&mut r)?,
                        })
                    })
                    .collect::<Result<_, DecodeError>>()?;
                Message::Addr(v)
            }
            14 => Message::NotFound(inv(&mut r)?),
            15 => Message::SendHeaders,
            16 => Message::GetBlockTxn(GetBlockTxn::decode(&mut r)?),
            17 => Message::BlockTxn(BlockTxn::decode(&mut r)?),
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

    fn version() -> Message {
        Message::Version {
            version: PROTOCOL_VERSION,
            services: 1,
            height: 42,
            timestamp: 1_700_000_000,
            addr_from: "203.0.113.7:9733"
                .parse()
                .unwrap_or_else(|_| unreachable!()),
            nonce: 7,
            relay: true,
        }
    }

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap_or_else(|_| unreachable!())
    }

    #[test]
    fn ida_y_vuelta() {
        for m in [
            version(),
            Message::Verack,
            Message::Ping(9),
            Message::Pong(9),
            Message::Inv(vec![(InvKind::Block, Hash48([1; 48]))]),
            Message::GetData(vec![(InvKind::Tx, Hash48([2; 48]))]),
            Message::NotFound(vec![(InvKind::Tx, Hash48([3; 48]))]),
            Message::GetHeaders(vec![Hash48([4; 48]); MAX_LOCATOR]),
            Message::Headers(vec![
                HeaderEntry {
                    header: BlockHeader {
                        version: 1,
                        prev_block: Hash48([1; 48]),
                        merkle_root: Hash48([2; 48]),
                        witness_root: Hash48([3; 48]),
                        time: 7,
                        bits: 0x207f_ffff,
                        nonce: 9,
                    },
                    aux_pow: None,
                },
                HeaderEntry {
                    header: BlockHeader {
                        version: 1,
                        prev_block: Hash48([5; 48]),
                        merkle_root: Hash48([6; 48]),
                        witness_root: Hash48([7; 48]),
                        time: 8,
                        bits: 0x1d00_ffff,
                        nonce: 0,
                    },
                    aux_pow: Some(AuxPow {
                        parent_coinbase: vec![1, 2, 3],
                        coinbase_branch: vec![quantic_primitives::Hash32([8; 32])],
                        parent_header: [9; 80],
                    }),
                },
            ]),
            Message::GetAddr,
            Message::SendHeaders,
            Message::Addr(vec![
                AddrEntry {
                    time: 1,
                    services: 1,
                    addr: addr("198.51.100.1:9733"),
                },
                AddrEntry {
                    time: 2,
                    services: 0,
                    addr: addr("[2001:db8::1]:19733"),
                },
            ]),
        ] {
            let got = Message::decode(&m.encode());
            assert_eq!(got, Ok(m));
        }
    }

    /// La codificación es estable: cambiarla rompe la compatibilidad entre versiones.
    #[test]
    fn codificacion_estable_de_addr() {
        let m = Message::Addr(vec![AddrEntry {
            time: 0x0102,
            services: 1,
            addr: addr("1.2.3.4:9733"),
        }]);
        let hex: String = m.encode().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "0d01\
             0201000000000000\
             0100000000000000\
             00000000000000000000ffff01020304\
             0526"
        );
    }

    #[test]
    fn version_con_relay_invalido_se_rechaza() {
        let mut b = version().encode();
        if let Some(last) = b.last_mut() {
            *last = 2;
        }
        assert!(Message::decode(&b).is_err());
    }

    fn over_limit(tag: u8, n: usize) -> Vec<u8> {
        // Solo el prefijo de longitud: el tope debe saltar antes de leer (o reservar) nada.
        let mut b = vec![tag];
        write_varint(&mut b, n as u64);
        b
    }

    #[test]
    fn topes_por_mensaje() {
        assert_eq!(
            Message::decode(&over_limit(TAG_ADDR, MAX_ADDR + 1)),
            Err(DecodeError::TooLong(MAX_ADDR as u64 + 1))
        );
        for tag in [4, 5, 14] {
            assert_eq!(
                Message::decode(&over_limit(tag, MAX_INV + 1)),
                Err(DecodeError::TooLong(MAX_INV as u64 + 1))
            );
        }
        assert_eq!(
            Message::decode(&over_limit(7, MAX_HEADERS + 1)),
            Err(DecodeError::TooLong(MAX_HEADERS as u64 + 1))
        );
        assert_eq!(
            Message::decode(&over_limit(6, MAX_LOCATOR + 1)),
            Err(DecodeError::TooLong(MAX_LOCATOR as u64 + 1))
        );
        // Un número enorme declarado no reserva memoria: falla de inmediato.
        assert!(Message::decode(&over_limit(TAG_ADDR, u32::MAX as usize)).is_err());
    }

    #[test]
    fn addr_en_el_limite_se_acepta() {
        let v = vec![
            AddrEntry {
                time: 1,
                services: 1,
                addr: addr("10.0.0.1:1"),
            };
            MAX_ADDR
        ];
        assert_eq!(
            Message::decode(&Message::Addr(v.clone()).encode()),
            Ok(Message::Addr(v))
        );
    }
}
