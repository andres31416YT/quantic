//! Encabezado de un lote de una L2 y su raíz de 32 B, la que se publica en la extensión
//! `0x0002` (`docs/l2/diseno-encabezado-lote.md`, QIP-0003).
//!
//! Es diseño de L2: vive en el testkit y ni el consenso ni el nodo lo usan. Para la cadena
//! base la raíz son 32 bytes opacos.
use quantic_crypto::hash::{sha3_256, tags};
use quantic_primitives::Hash48;

/// Única versión definida del encabezado.
pub const VERSION: u32 = 1;
/// Largo fijo del encabezado serializado.
pub const BYTES: usize = 4 + 48 + 8 + 48 + 48 + 32;

/// Encabezado de un lote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncabezadoLote {
    /// Versión del formato ([`VERSION`]).
    pub version: u32,
    /// Id de la federación (o de la L2): 48 B fijos desde su creación.
    pub federacion: Hash48,
    /// Número de lote: 0, 1, 2…
    pub numero: u64,
    /// Raíz de Merkle del estado después del lote.
    pub raiz_estado: Hash48,
    /// Raíz de Merkle de las transacciones del lote.
    pub raiz_txs: Hash48,
    /// [`EncabezadoLote::raiz`] del lote anterior; ceros solo en el lote 0.
    pub anterior: [u8; 32],
}

impl EncabezadoLote {
    /// Serialización: los campos en orden, de largo fijo, enteros en little-endian.
    pub fn to_bytes(&self) -> [u8; BYTES] {
        let v = [
            self.version.to_le_bytes().as_slice(),
            &self.federacion.0,
            &self.numero.to_le_bytes(),
            &self.raiz_estado.0,
            &self.raiz_txs.0,
            &self.anterior,
        ]
        .concat();
        v.try_into().expect("largo fijo")
    }

    /// Raíz que se publica: SHA3-256(largo de la etiqueta ‖ `QTC-L2-BATCH-v1` ‖ encabezado).
    pub fn raiz(&self) -> [u8; 32] {
        let tag = tags::L2_BATCH.as_bytes();
        sha3_256(&[&[tag.len() as u8], tag, &self.to_bytes()].concat())
    }
}

/// Encabezado de PRUEBA (sin valor), el mismo de `spec/vectors/lote_l2.json`.
pub fn lote_de_prueba() -> EncabezadoLote {
    EncabezadoLote {
        version: VERSION,
        federacion: Hash48([0x11; 48]),
        numero: 7,
        raiz_estado: Hash48([0x22; 48]),
        raiz_txs: Hash48([0x33; 48]),
        anterior: [0x44; 32],
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn cambiar_cualquier_campo_cambia_la_raiz() {
        let base = lote_de_prueba();
        let mut raices = HashSet::from([base.raiz()]);
        let cambios: [fn(&mut EncabezadoLote); 6] = [
            |e| e.version += 1,
            |e| e.federacion.0[47] ^= 1,
            |e| e.numero += 1,
            |e| e.raiz_estado.0[0] ^= 1,
            |e| e.raiz_txs.0[0] ^= 1,
            |e| e.anterior[31] ^= 1,
        ];
        for (i, f) in cambios.iter().enumerate() {
            let mut e = base.clone();
            f(&mut e);
            assert!(raices.insert(e.raiz()), "campo {i}");
        }
        // Dos campos del mismo largo intercambiados tampoco dan la misma raíz.
        let mut e = base.clone();
        std::mem::swap(&mut e.raiz_estado, &mut e.raiz_txs);
        assert!(raices.insert(e.raiz()));
    }

    #[test]
    fn cada_byte_serializado_es_de_un_solo_campo() {
        let b = lote_de_prueba().to_bytes();
        assert_eq!(b.len(), 188);
        assert_eq!(b[..4], [1, 0, 0, 0]);
        assert_eq!(b[4..52], [0x11; 48]);
        assert_eq!(b[52..60], [7, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(b[60..108], [0x22; 48]);
        assert_eq!(b[108..156], [0x33; 48]);
        assert_eq!(b[156..], [0x44; 32]);
    }
}
