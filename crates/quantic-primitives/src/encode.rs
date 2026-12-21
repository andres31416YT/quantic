//! Codificación canónica de consenso. Reglas:
//! 1. Enteros en little-endian.
//! 2. Longitudes como CompactSize **mínimo** (una codificación no mínima es inválida).
//! 3. Ningún byte sobrante al final de un objeto.
//! 4. Toda longitud se comprueba contra un tope antes de reservar memoria.
use thiserror::Error;

use crate::{Amount, Hash32, Hash48};

/// Tope de elementos de cualquier vector decodificado (anti-DoS de memoria).
pub const MAX_VEC_LEN: u64 = 8 * 1024 * 1024 * 2;

/// Error de decodificación.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum DecodeError {
    /// Faltan bytes.
    #[error("fin de datos inesperado")]
    UnexpectedEof,
    /// CompactSize no mínimo.
    #[error("CompactSize no canónico")]
    NonCanonicalVarInt,
    /// Longitud por encima del tope.
    #[error("longitud {0} excede el máximo")]
    TooLong(u64),
    /// Sobran bytes tras el objeto.
    #[error("bytes sobrantes")]
    TrailingBytes,
    /// Valor fuera de rango.
    #[error("valor inválido: {0}")]
    Invalid(&'static str),
}

/// Objeto serializable de forma canónica.
pub trait Encodable {
    /// Escribe el objeto al final de `out`.
    fn encode(&self, out: &mut Vec<u8>);
    /// Serializa a un vector nuevo.
    fn to_bytes(&self) -> Vec<u8> {
        let mut v = Vec::new();
        self.encode(&mut v);
        v
    }
}

/// Objeto deserializable de forma canónica.
pub trait Decodable: Sized {
    /// Lee el objeto desde el cursor.
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
    /// Decodifica exigiendo que se consuman todos los bytes.
    fn from_bytes(b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(b);
        let v = Self::decode(&mut r)?;
        if !r.is_empty() {
            return Err(DecodeError::TrailingBytes);
        }
        Ok(v)
    }
}

/// Cursor de lectura sin copias.
pub struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    /// Nuevo cursor.
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }
    /// ¿Quedan bytes?
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
    /// Bytes que quedan por leer.
    pub fn remaining(&self) -> usize {
        self.buf.len()
    }
    /// Lee `n` bytes.
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if self.buf.len() < n {
            return Err(DecodeError::UnexpectedEof);
        }
        let (h, t) = self.buf.split_at(n);
        self.buf = t;
        Ok(h)
    }
    /// Lee un arreglo fijo.
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let s = self.take(N)?;
        <[u8; N]>::try_from(s).map_err(|_| DecodeError::UnexpectedEof)
    }
    /// Lee un CompactSize canónico.
    pub fn varint(&mut self) -> Result<u64, DecodeError> {
        let [b] = self.array::<1>()?;
        let v = match b {
            0xfd => {
                let v = u16::from_le_bytes(self.array()?) as u64;
                if v < 0xfd {
                    return Err(DecodeError::NonCanonicalVarInt);
                }
                v
            }
            0xfe => {
                let v = u32::from_le_bytes(self.array()?) as u64;
                if v <= 0xffff {
                    return Err(DecodeError::NonCanonicalVarInt);
                }
                v
            }
            0xff => {
                let v = u64::from_le_bytes(self.array()?);
                if v <= 0xffff_ffff {
                    return Err(DecodeError::NonCanonicalVarInt);
                }
                v
            }
            n => n as u64,
        };
        Ok(v)
    }
    /// Lee una longitud con tope.
    pub fn len_prefix(&mut self, max: u64) -> Result<usize, DecodeError> {
        let n = self.varint()?;
        if n > max {
            return Err(DecodeError::TooLong(n));
        }
        usize::try_from(n).map_err(|_| DecodeError::TooLong(n))
    }
    /// Lee bytes con prefijo de longitud.
    pub fn bytes(&mut self, max: u64) -> Result<Vec<u8>, DecodeError> {
        let n = self.len_prefix(max)?;
        Ok(self.take(n)?.to_vec())
    }
}

/// Escribe un CompactSize mínimo.
pub fn write_varint(out: &mut Vec<u8>, v: u64) {
    match v {
        0..=0xfc => out.push(v as u8),
        0xfd..=0xffff => {
            out.push(0xfd);
            out.extend_from_slice(&(v as u16).to_le_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(0xfe);
            out.extend_from_slice(&(v as u32).to_le_bytes());
        }
        _ => {
            out.push(0xff);
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// Escribe bytes con prefijo de longitud.
pub fn write_bytes(out: &mut Vec<u8>, b: &[u8]) {
    write_varint(out, b.len() as u64);
    out.extend_from_slice(b);
}

macro_rules! int_codec {
    ($t:ty) => {
        impl Encodable for $t {
            fn encode(&self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }
        }
        impl Decodable for $t {
            fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                Ok(<$t>::from_le_bytes(r.array()?))
            }
        }
    };
}
int_codec!(u8);
int_codec!(u16);
int_codec!(u32);
int_codec!(u64);
int_codec!(i64);

impl Encodable for Hash48 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0);
    }
}
impl Decodable for Hash48 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Hash48(r.array()?))
    }
}
impl Encodable for Hash32 {
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0);
    }
}
impl Decodable for Hash32 {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Hash32(r.array()?))
    }
}
impl Encodable for Amount {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out)
    }
}
impl Decodable for Amount {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let a = Amount(u64::decode(r)?);
        if !a.is_valid() {
            return Err(DecodeError::Invalid("monto fuera de rango"));
        }
        Ok(a)
    }
}

impl<T: Encodable> Encodable for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        write_varint(out, self.len() as u64);
        for x in self {
            x.encode(out);
        }
    }
}
impl<T: Decodable> Decodable for Vec<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let n = r.len_prefix(MAX_VEC_LEN)?;
        // No se reserva `n` de golpe: un atacante podría declarar millones de elementos.
        let mut v = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            v.push(T::decode(r)?);
        }
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_rejects_non_canonical() {
        let mut r = Reader::new(&[0xfd, 0x10, 0x00]);
        assert_eq!(r.varint(), Err(DecodeError::NonCanonicalVarInt));
    }

    /// H12: en cada largo, el mayor valor que cabía en el anterior no vale, y el siguiente sí.
    #[test]
    fn varint_de_5_y_9_bytes_solo_minimo() {
        let lee = |marca: u8, v: &[u8]| Reader::new(&[&[marca], v].concat()).varint();
        let no = Err(DecodeError::NonCanonicalVarInt);
        assert_eq!(lee(0xfd, &0xfcu16.to_le_bytes()), no);
        assert_eq!(lee(0xfd, &0xfdu16.to_le_bytes()), Ok(0xfd));
        for v in [0, 0xfc, 0xffffu32] {
            assert_eq!(lee(0xfe, &v.to_le_bytes()), no, "{v}");
        }
        assert_eq!(lee(0xfe, &0x1_0000u32.to_le_bytes()), Ok(0x1_0000));
        for v in [0, 0xffff, 0xffff_ffffu64] {
            assert_eq!(lee(0xff, &v.to_le_bytes()), no, "{v}");
        }
        assert_eq!(
            lee(0xff, &0x1_0000_0000u64.to_le_bytes()),
            Ok(0x1_0000_0000)
        );
    }

    /// H14: ningún monto decodificado pasa de `MAX_MONEY`.
    #[test]
    fn monto_por_encima_del_tope_no_decodifica() {
        const TOPE: u64 = 3_000_000_000_000_000; // 30 M QTIC
        assert_eq!(Amount::from_bytes(&TOPE.to_le_bytes()), Ok(Amount(TOPE)));
        for v in [TOPE + 1, u64::MAX] {
            assert_eq!(
                Amount::from_bytes(&v.to_le_bytes()),
                Err(DecodeError::Invalid("monto fuera de rango"))
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn varint_roundtrip(v: u64) {
            let mut out = Vec::new();
            write_varint(&mut out, v);
            let mut r = Reader::new(&out);
            proptest::prop_assert_eq!(r.varint().unwrap(), v);
            proptest::prop_assert!(r.is_empty());
        }
    }
}
