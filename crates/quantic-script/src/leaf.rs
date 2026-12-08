//! Hojas de gasto y árbol de compromisos.
//!
//! `commitment = raíz` de un árbol cuyas hojas son `H_leaf(versión ‖ datos)` y cuyos nodos
//! internos son `H_branch(min(a,b) ‖ max(a,b))` (orden lexicográfico: la prueba no necesita
//! bits de dirección). Profundidad máxima 8 (256 hojas).
use quantic_crypto::{
    hash::{tagged, tags},
    hybrid, mldsa, schnorr, slhdsa,
};
use quantic_primitives::Hash48;

/// Profundidad máxima del árbol de hojas.
pub const MAX_DEPTH: usize = 8;

/// Versiones de hoja conocidas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum LeafVersion {
    /// Hoja A: Schnorr + ML-DSA-87.
    Hybrid = 0x01,
    /// Hoja B: recuperación SLH-DSA (solo con la válvula de emergencia activa).
    Recovery = 0x02,
}

/// Hoja decodificada.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leaf {
    /// Hoja A.
    Hybrid(hybrid::PublicKey),
    /// Hoja B.
    Recovery {
        /// Conjunto de parámetros SLH-DSA.
        params: slhdsa::Params,
        /// Llave pública SLH-DSA.
        pk: Vec<u8>,
    },
    /// Versión desconocida: reservada para soft forks futuros.
    Unknown {
        /// Byte de versión.
        version: u8,
        /// Datos sin interpretar.
        data: Vec<u8>,
    },
}

impl Leaf {
    /// Serializa: versión ‖ datos.
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Leaf::Hybrid(pk) => [&[LeafVersion::Hybrid as u8][..], &pk.schnorr, &pk.mldsa].concat(),
            Leaf::Recovery { params, pk } => {
                [&[LeafVersion::Recovery as u8, params.id()][..], pk].concat()
            }
            Leaf::Unknown { version, data } => [&[*version][..], data].concat(),
        }
    }

    /// Decodifica con longitudes exactas.
    pub fn decode(b: &[u8]) -> Option<Leaf> {
        let (&v, rest) = b.split_first()?;
        match v {
            0x01 => {
                if rest.len() != schnorr::PK_LEN + mldsa::PK_LEN {
                    return None;
                }
                let (s, m) = rest.split_at(schnorr::PK_LEN);
                Some(Leaf::Hybrid(hybrid::PublicKey {
                    schnorr: s.try_into().ok()?,
                    mldsa: m.to_vec(),
                }))
            }
            0x02 => {
                let (&p, pk) = rest.split_first()?;
                let params = slhdsa::Params::from_id(p)?;
                if pk.len() != 2 * params.n() {
                    return None;
                }
                Some(Leaf::Recovery {
                    params,
                    pk: pk.to_vec(),
                })
            }
            version => Some(Leaf::Unknown {
                version,
                data: rest.to_vec(),
            }),
        }
    }

    /// ¿Exige commit-reveal bajo la válvula de emergencia? Toda hoja que publica llaves
    /// híbridas al gastarse (hoy la 0x01): una computadora cuántica que rompe la Schnorr al
    /// verla en la mempool solo puede robar si la revelación no está atada a un commit anterior.
    /// Cada hoja nueva con llaves híbridas tiene que devolver `true` aquí.
    pub fn needs_commit_reveal(&self) -> bool {
        match self {
            Leaf::Hybrid(_) => true,
            // SLH-DSA es post-cuántica; y una hoja desconocida no tiene llaves para el consenso.
            Leaf::Recovery { .. } | Leaf::Unknown { .. } => false,
        }
    }

    /// Hash de la hoja.
    pub fn hash(&self) -> Hash48 {
        tagged(tags::LEAF, &[&self.encode()])
    }
}

/// Nodo interno con hijos ordenados.
pub fn branch(a: &Hash48, b: &Hash48) -> Hash48 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    tagged(tags::BRANCH, &[&lo.0, &hi.0])
}

/// Recorre la prueba desde la hoja hasta la raíz.
pub fn root_from_path(leaf: &Hash48, path: &[Hash48]) -> Option<Hash48> {
    if path.len() > MAX_DEPTH {
        return None;
    }
    Some(path.iter().fold(*leaf, |acc, sib| branch(&acc, sib)))
}

/// Construye el compromiso de una salida con dos hojas (A y B), el caso estándar.
/// Devuelve (raíz, prueba de A, prueba de B).
pub fn standard_commitment(a: &Leaf, b: &Leaf) -> (Hash48, Vec<Hash48>, Vec<Hash48>) {
    let (ha, hb) = (a.hash(), b.hash());
    (branch(&ha, &hb), vec![hb], vec![ha])
}
