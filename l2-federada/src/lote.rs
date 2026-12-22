//! Armado y verificación de lotes. El encabezado y su raíz son los de
//! `docs/l2/diseno-encabezado-lote.md`, sin cambios.
use quantic_crypto::hash::{sha3_256, tags};
use quantic_primitives::Hash48;
use thiserror::Error;

use crate::{
    estado::{CadenaBase, Estado},
    merkle,
    tx::{Firmada, TxError},
};

/// Versión del encabezado.
pub const VERSION: u32 = 1;
/// Largo fijo del encabezado.
pub const BYTES: usize = 188;

/// Encabezado de un lote (188 B).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncabezadoLote {
    /// Versión del formato.
    pub version: u32,
    /// Id de la federación.
    pub federacion: Hash48,
    /// Número de lote: 0, 1, 2…
    pub numero: u64,
    /// Raíz del estado después del lote.
    pub raiz_estado: Hash48,
    /// Raíz de las transacciones del lote, en orden.
    pub raiz_txs: Hash48,
    /// Raíz del lote anterior; ceros en el lote 0.
    pub anterior: [u8; 32],
}

impl EncabezadoLote {
    /// Los campos en orden, de largo fijo, en little-endian.
    pub fn to_bytes(&self) -> [u8; BYTES] {
        let mut b = [0u8; BYTES];
        let partes: [&[u8]; 6] = [
            &self.version.to_le_bytes(),
            &self.federacion.0,
            &self.numero.to_le_bytes(),
            &self.raiz_estado.0,
            &self.raiz_txs.0,
            &self.anterior,
        ];
        let mut i = 0;
        for p in partes {
            b[i..i + p.len()].copy_from_slice(p);
            i += p.len();
        }
        b
    }

    /// Lo que se publica en la extensión `0x0002`.
    pub fn raiz(&self) -> [u8; 32] {
        let tag = tags::L2_BATCH.as_bytes();
        sha3_256(&[&[tag.len() as u8], tag, &self.to_bytes()[..]].concat())
    }
}

/// Un lote: su encabezado, sus transacciones y los retiros que hay que pagar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lote {
    /// Encabezado.
    pub encabezado: EncabezadoLote,
    /// Transacciones, en orden.
    pub txs: Vec<Firmada>,
    /// `(destino, monto)` de cada retiro, en orden.
    pub retiros: Vec<(Hash48, u64)>,
}

/// Por qué no vale un lote.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum LoteError {
    /// Una transacción no vale. El lote entero queda fuera.
    #[error("transacción {0}: {1}")]
    Tx(usize, TxError),
    /// Versión, federación, número o encabezado anterior que no siguen al lote previo.
    #[error("no sigue al lote anterior")]
    NoSigue,
    /// La raíz del estado o de las transacciones no es la que dan los datos.
    #[error("las raíces no coinciden con los datos")]
    Raices,
}

/// Aplica `txs` a una copia de `estado`. Si todas valen, devuelve el estado nuevo y los retiros.
fn aplicar(
    estado: &Estado,
    txs: &[Firmada],
    cadena: &dyn CadenaBase,
) -> Result<(Estado, Vec<(Hash48, u64)>), LoteError> {
    let mut e = estado.clone();
    let mut retiros = Vec::new();
    for (i, t) in txs.iter().enumerate() {
        if let Some(r) = e.aplicar(t, cadena).map_err(|err| LoteError::Tx(i, err))? {
            retiros.push(r);
        }
    }
    Ok((e, retiros))
}

fn raiz_txs(txs: &[Firmada]) -> Hash48 {
    merkle::raiz(&txs.iter().map(Firmada::txid).collect::<Vec<_>>())
}

impl Lote {
    /// Arma el lote que sigue a `anterior` (`None` para el lote 0). Si una transacción no vale,
    /// no hay lote y `estado` no cambia: la federación tiene que sacarla.
    pub fn armar(
        estado: &mut Estado,
        anterior: Option<&EncabezadoLote>,
        txs: Vec<Firmada>,
        cadena: &dyn CadenaBase,
    ) -> Result<Self, LoteError> {
        let (nuevo, retiros) = aplicar(estado, &txs, cadena)?;
        let encabezado = EncabezadoLote {
            version: VERSION,
            federacion: estado.config().federacion,
            numero: anterior.map_or(0, |a| a.numero + 1),
            raiz_estado: nuevo.raiz(),
            raiz_txs: raiz_txs(&txs),
            anterior: anterior.map_or([0; 32], EncabezadoLote::raiz),
        };
        *estado = nuevo;
        Ok(Self {
            encabezado,
            txs,
            retiros,
        })
    }

    /// Lo que hace un verificador: comprueba que el lote sigue a `anterior` y que, aplicado a
    /// `estado`, da exactamente sus raíces. Si vale, avanza `estado`; si no, no lo toca. Los
    /// depósitos se comprueban contra la vista de la cadena base **del verificador**.
    pub fn verificar(
        &self,
        estado: &mut Estado,
        anterior: Option<&EncabezadoLote>,
        cadena: &dyn CadenaBase,
    ) -> Result<(), LoteError> {
        let e = &self.encabezado;
        let sigue = e.version == VERSION
            && e.federacion == estado.config().federacion
            && e.numero == anterior.map_or(0, |a| a.numero + 1)
            && e.anterior == anterior.map_or([0; 32], EncabezadoLote::raiz);
        if !sigue {
            return Err(LoteError::NoSigue);
        }
        let (nuevo, retiros) = aplicar(estado, &self.txs, cadena)?;
        if nuevo.raiz() != e.raiz_estado
            || raiz_txs(&self.txs) != e.raiz_txs
            || retiros != self.retiros
        {
            return Err(LoteError::Raices);
        }
        *estado = nuevo;
        Ok(())
    }
}
