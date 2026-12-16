//! `mempool.dat`: la mempool guardada al apagar el nodo, para recargarla al arrancar.
//!
//! El archivo **no es de confianza**: solo trae transacciones candidatas. Al recargarlas, cada
//! una vuelve a pasar por [`crate::Mempool::accept`] (firmas, UTXO actual, bloqueos por tiempo,
//! madurez, tarifa, límites de paquete y de memoria), igual que una tx que llega por la red.
//!
//! ```text
//! "QMPL" ‖ versión (1 B) ‖ bytes mágicos de la red (4 B) ‖ hora de guardado (u64 LE)
//!        ‖ cantidad (u32 LE)
//!        ‖ por tx: altura de entrada (u64 LE) ‖ largo (u32 LE) ‖ tx serializada
//!        ‖ SHA3-384 de todo lo anterior (48 B)
//! ```
//!
//! La lectura es estricta: suma de control, magia, versión, red, cantidad y largos coherentes,
//! cada tx en su forma canónica y nada sobrante. Cualquier falla descarta el archivo entero.
use quantic_crypto::hash::sha3_384;
use quantic_primitives::{Decodable, Encodable, Transaction};

/// Magia del archivo.
pub const MAGIC: [u8; 4] = *b"QMPL";
/// Versión del formato.
pub const VERSION: u8 = 1;
/// Magia + versión + red + hora + cantidad.
const HEADER: usize = 4 + 1 + 4 + 8 + 4;
/// Altura de entrada + largo, por tx.
const RECORD_HEADER: usize = 8 + 4;
/// SHA3-384.
const SUM: usize = 48;

/// `mempool.dat` dañado, de otra versión o de otra red.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("mempool.dat inválido: {0}")]
pub struct DecodeError(pub &'static str);

/// Contenido leído (todavía sin validar contra la cadena).
#[derive(Debug, PartialEq, Eq)]
pub struct Saved {
    /// Hora Unix a la que se guardó.
    pub saved_at: u64,
    /// Transacciones con su altura de entrada, padres antes que hijos.
    pub txs: Vec<(Transaction, u64)>,
}

/// Serializa. `txs` debe ir con cada padre antes que sus hijos (ver
/// [`crate::Mempool::snapshot`]).
pub fn encode(network: [u8; 4], saved_at: u64, txs: &[(Transaction, u64)]) -> Vec<u8> {
    let mut o = Vec::new();
    o.extend_from_slice(&MAGIC);
    o.push(VERSION);
    o.extend_from_slice(&network);
    o.extend_from_slice(&saved_at.to_le_bytes());
    // Una mempool de 300 MB no llega ni cerca de 2³² tx.
    o.extend_from_slice(&u32::try_from(txs.len()).unwrap_or(u32::MAX).to_le_bytes());
    for (tx, h) in txs {
        let b = tx.to_bytes();
        o.extend_from_slice(&h.to_le_bytes());
        o.extend_from_slice(&u32::try_from(b.len()).unwrap_or(u32::MAX).to_le_bytes());
        o.extend_from_slice(&b);
    }
    let sum = sha3_384(&o);
    o.extend_from_slice(&sum.0);
    o
}

fn u32_at(b: &[u8], pos: usize) -> Result<u32, DecodeError> {
    b.get(pos..pos + 4)
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
        .ok_or(DecodeError("truncado"))
}

fn u64_at(b: &[u8], pos: usize) -> Result<u64, DecodeError> {
    b.get(pos..pos + 8)
        .and_then(|s| s.try_into().ok())
        .map(u64::from_le_bytes)
        .ok_or(DecodeError("truncado"))
}

/// Lee el archivo de la red `network`. Estricto: ver el módulo.
pub fn decode(bytes: &[u8], network: [u8; 4]) -> Result<Saved, DecodeError> {
    if bytes.len() < HEADER + SUM {
        return Err(DecodeError("truncado"));
    }
    let (body, sum) = bytes.split_at(bytes.len() - SUM);
    if sha3_384(body).0[..] != *sum {
        return Err(DecodeError("suma de control"));
    }
    if body[..4] != MAGIC {
        return Err(DecodeError("magia"));
    }
    if body[4] != VERSION {
        return Err(DecodeError("versión"));
    }
    if body[5..9] != network {
        return Err(DecodeError("es de otra red"));
    }
    let saved_at = u64_at(body, 9)?;
    let count = u32_at(body, 17)? as usize;
    // Cada registro ocupa al menos su encabezado: una cantidad imposible se rechaza antes de
    // reservar memoria.
    if count > (body.len() - HEADER) / RECORD_HEADER {
        return Err(DecodeError("cantidad"));
    }
    let mut txs = Vec::with_capacity(count);
    let mut pos = HEADER;
    for _ in 0..count {
        let h = u64_at(body, pos)?;
        let len = u32_at(body, pos + 8)? as usize;
        pos += RECORD_HEADER;
        let raw = body
            .get(pos..pos.checked_add(len).ok_or(DecodeError("largo"))?)
            .ok_or(DecodeError("truncado"))?;
        let tx = Transaction::from_bytes(raw).map_err(|_| DecodeError("tx mal formada"))?;
        txs.push((tx, h));
        pos += len;
    }
    if pos != body.len() {
        return Err(DecodeError("bytes sobrantes"));
    }
    Ok(Saved { saved_at, txs })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use quantic_primitives::{Amount, Hash48, OutPoint, TxIn, TxOut, Witness};

    const RED: [u8; 4] = *b"QTI\x03";

    fn tx(n: u8) -> Transaction {
        Transaction {
            version: 1,
            inputs: vec![TxIn {
                prevout: OutPoint {
                    txid: Hash48([n; 48]),
                    vout: u32::from(n),
                },
                sequence: u32::MAX,
                witness: Witness(vec![vec![n; 10 + usize::from(n)]]),
            }],
            outputs: vec![TxOut::pay(Amount(1_000 + u64::from(n)), Hash48([n; 48]))],
            lock_time: 0,
            extensions: Vec::new(),
        }
    }

    fn muestra() -> Vec<u8> {
        encode(RED, 1_800_000_000, &[(tx(1), 5), (tx(2), 7), (tx(3), 9)])
    }

    #[test]
    fn ida_y_vuelta() {
        let s = decode(&muestra(), RED).unwrap();
        assert_eq!(s.saved_at, 1_800_000_000);
        assert_eq!(s.txs, vec![(tx(1), 5), (tx(2), 7), (tx(3), 9)]);
        let vacio = encode(RED, 1, &[]);
        assert_eq!(decode(&vacio, RED).unwrap().txs, Vec::new());
    }

    /// Cualquier byte cambiado se detecta (suma de control).
    #[test]
    fn corrupto_en_cualquier_byte() {
        let b = muestra();
        for i in 0..b.len() {
            let mut c = b.clone();
            c[i] ^= 0x01;
            assert!(decode(&c, RED).is_err(), "byte {i}");
        }
    }

    /// Cualquier largo menor al real (archivo truncado por un corte de luz) se rechaza, y
    /// también agregar bytes al final.
    #[test]
    fn truncado_o_con_sobrantes() {
        let b = muestra();
        for n in 0..b.len() {
            assert!(decode(&b[..n], RED).is_err(), "largo {n}");
        }
        let mut mas = b.clone();
        mas.push(0);
        assert!(decode(&mas, RED).is_err());
    }

    /// Archivo bien sumado pero de otra red, otra versión, con una cantidad imposible, un largo
    /// que se sale o una tx que no es canónica: se rechaza.
    #[test]
    fn bien_sumado_pero_invalido() {
        let resumar = |mut body: Vec<u8>| {
            let s = sha3_384(&body);
            body.extend_from_slice(&s.0);
            body
        };
        let b = muestra();
        let body = b[..b.len() - SUM].to_vec();
        assert_eq!(decode(&b, *b"QTI\x01"), Err(DecodeError("es de otra red")));
        let mut v = body.clone();
        v[4] = 2;
        assert_eq!(decode(&resumar(v), RED), Err(DecodeError("versión")));
        let mut v = body.clone();
        v[..4].copy_from_slice(b"XXXX");
        assert_eq!(decode(&resumar(v), RED), Err(DecodeError("magia")));
        let mut v = body.clone();
        v[17..21].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode(&resumar(v), RED), Err(DecodeError("cantidad")));
        let mut v = body.clone();
        v[17..21].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            decode(&resumar(v), RED),
            Err(DecodeError("bytes sobrantes"))
        );
        let mut v = body.clone();
        v[HEADER + 8..HEADER + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&resumar(v), RED).is_err());
        // Largo un byte más corto: la tx queda mal formada.
        let mut v = body;
        let len = u32::from_le_bytes(v[HEADER + 8..HEADER + 12].try_into().unwrap());
        v[HEADER + 8..HEADER + 12].copy_from_slice(&(len - 1).to_le_bytes());
        assert!(decode(&resumar(v), RED).is_err());
    }
}
