//! Hojas de gasto y árbol de compromisos.
//!
//! `commitment = raíz` de un árbol cuyas hojas son `H_leaf(versión ‖ datos)` y cuyos nodos
//! internos son `H_branch(min(a,b) ‖ max(a,b))` (orden lexicográfico: la prueba no necesita
//! bits de dirección). Profundidad máxima 8 (256 hojas).
use quantic_crypto::{
    hash::{self, tagged, tags},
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
    /// Hoja de política: multifirma híbrida k-de-n + bloqueos + hashlock.
    Policy = 0x03,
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
    /// Hoja de política (0x03).
    Policy(PolicyLeaf),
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
            // EXPERIMENTAL solo-schnorr: la hoja 0x01 lleva solo la llave Schnorr.
            Leaf::Hybrid(pk) => [&[LeafVersion::Hybrid as u8][..], &pk.schnorr].concat(),
            Leaf::Recovery { params, pk } => {
                [&[LeafVersion::Recovery as u8, params.id()][..], pk].concat()
            }
            Leaf::Policy(p) => p.encode(),
            Leaf::Unknown { version, data } => [&[*version][..], data].concat(),
        }
    }

    /// Decodifica con longitudes exactas.
    pub fn decode(b: &[u8]) -> Option<Leaf> {
        let (&v, rest) = b.split_first()?;
        match v {
            0x01 => {
                // EXPERIMENTAL solo-schnorr: sin llave ML-DSA.
                if rest.len() != schnorr::PK_LEN {
                    return None;
                }
                Some(Leaf::Hybrid(hybrid::PublicKey {
                    schnorr: rest.try_into().ok()?,
                    mldsa: Vec::new(),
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
            // La versión 0x03 es conocida: una codificación que no cuadra es inválida, no
            // "desconocida".
            0x03 => PolicyLeaf::decode(rest).map(Leaf::Policy),
            version => Some(Leaf::Unknown {
                version,
                data: rest.to_vec(),
            }),
        }
    }

    /// ¿Exige commit-reveal bajo la válvula de emergencia? Toda hoja que publica llaves
    /// híbridas al gastarse (la 0x01 y la 0x03): una computadora cuántica que rompe la Schnorr al
    /// verla en la mempool solo puede robar si la revelación no está atada a un commit anterior.
    /// Cada hoja nueva con llaves híbridas tiene que devolver `true` aquí.
    pub fn needs_commit_reveal(&self) -> bool {
        match self {
            Leaf::Hybrid(_) | Leaf::Policy(_) => true,
            // SLH-DSA es post-cuántica; y una hoja desconocida no tiene llaves para el consenso.
            Leaf::Recovery { .. } | Leaf::Unknown { .. } => false,
        }
    }

    /// Hash de la hoja.
    pub fn hash(&self) -> Hash48 {
        tagged(tags::LEAF, &[&self.encode()])
    }
}

/// Firmantes máximos de una hoja de política.
pub const POLICY_MAX_N: usize = 16;
/// Firmas máximas de una hoja de política: el testigo tiene `4 + k` elementos y el tope es
/// `MAX_WITNESS_ITEMS` = 16.
pub const POLICY_MAX_K: usize = 12;
/// Bandera: hay `after` (bloqueo absoluto, como CLTV).
pub const POLICY_AFTER: u8 = 0x01;
/// Bandera: hay `older` (bloqueo relativo, como CSV).
pub const POLICY_OLDER: u8 = 0x02;
/// Bandera: hay hashlock.
pub const POLICY_HASHLOCK: u8 = 0x04;
/// Bits de `older` con significado: 31 (desactivado, tiene que ir a 0), 22 (tipo) y 0–15
/// (valor). Cualquier otro bit a 1 hace la hoja inválida.
pub const OLDER_ALLOWED_BITS: u32 = (1 << 31) | (1 << 22) | 0xFFFF;

/// Función de hash del hashlock. La preimagen mide exactamente 32 bytes en las dos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HashKind {
    /// SHA3-256.
    Sha3_256 = 0x01,
    /// SHA-256 simple, para intercambios atómicos con Bitcoin.
    Sha256 = 0x02,
}

impl HashKind {
    /// Desde el byte de la hoja.
    pub fn from_u8(b: u8) -> Option<Self> {
        match b {
            0x01 => Some(Self::Sha3_256),
            0x02 => Some(Self::Sha256),
            _ => None,
        }
    }

    /// Hash de una preimagen.
    pub fn digest(self, preimage: &[u8]) -> [u8; 32] {
        match self {
            Self::Sha3_256 => hash::sha3_256(preimage),
            Self::Sha256 => hash::sha256(preimage),
        }
    }
}

/// Hoja de política (0x03). Todas sus condiciones se combinan con **Y**; el **O** se hace con
/// varias hojas en el árbol de la salida.
///
/// ```text
/// 0x03 ‖ flags:u8 ‖ k:u8 ‖ n:u8 ‖ n × key_hash:48
///      ‖ [after:u32 LE]                  si flags & 0x01
///      ‖ [older:u32 LE]                  si flags & 0x02
///      ‖ [hash_kind:u8 ‖ hash_lock:32]   si flags & 0x04
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyLeaf {
    /// Firmas exigidas (`1 ≤ k ≤ min(n, 12)`).
    pub k: u8,
    /// Hashes de las `n` llaves híbridas (`key_hash`), sin repetir.
    pub keys: Vec<Hash48>,
    /// Bloqueo absoluto, como CLTV.
    pub after: Option<u32>,
    /// Bloqueo relativo, como CSV.
    pub older: Option<u32>,
    /// Hashlock: función y hash de 32 bytes.
    pub hashlock: Option<(HashKind, [u8; 32])>,
}

/// `key_hash = tagged("QTC-POLICY-KEY-v1", schnorr_pk ‖ mldsa_pk)`.
pub fn policy_key_hash(pk: &hybrid::PublicKey) -> Hash48 {
    tagged(tags::POLICY_KEY, &[&pk.schnorr, &pk.mldsa])
}

impl PolicyLeaf {
    /// ¿Cumple las reglas de forma? (`k`, `n`, llaves sin repetir, `older` sin bits de más).
    pub fn is_valid(&self) -> bool {
        let n = self.keys.len();
        let k = usize::from(self.k);
        if k == 0 || k > n || n > POLICY_MAX_N || k > POLICY_MAX_K {
            return false;
        }
        if self
            .older
            .is_some_and(|o| o & !OLDER_ALLOWED_BITS != 0 || o & (1 << 31) != 0)
        {
            return false;
        }
        let mut seen = std::collections::HashSet::with_capacity(n);
        self.keys.iter().all(|h| seen.insert(*h))
    }

    /// Byte de banderas.
    pub fn flags(&self) -> u8 {
        let mut f = 0;
        if self.after.is_some() {
            f |= POLICY_AFTER;
        }
        if self.older.is_some() {
            f |= POLICY_OLDER;
        }
        if self.hashlock.is_some() {
            f |= POLICY_HASHLOCK;
        }
        f
    }

    /// Codificación canónica, con el byte de versión.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + 48 * self.keys.len() + 4 + 4 + 33);
        out.extend_from_slice(&[
            LeafVersion::Policy as u8,
            self.flags(),
            self.k,
            u8::try_from(self.keys.len()).unwrap_or(u8::MAX),
        ]);
        for h in &self.keys {
            out.extend_from_slice(&h.0);
        }
        if let Some(a) = self.after {
            out.extend_from_slice(&a.to_le_bytes());
        }
        if let Some(o) = self.older {
            out.extend_from_slice(&o.to_le_bytes());
        }
        if let Some((kind, h)) = &self.hashlock {
            out.push(*kind as u8);
            out.extend_from_slice(h);
        }
        out
    }

    /// Decodifica los datos tras el byte de versión. `None` si no es canónica: banderas
    /// desconocidas, longitud que no cuadra, `k`/`n` fuera de rango, llaves repetidas, `older`
    /// con bits de más o `hash_kind` desconocido.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let (&[flags, k, n], rest) = b.split_first_chunk::<3>()?;
        if flags & !(POLICY_AFTER | POLICY_OLDER | POLICY_HASHLOCK) != 0 {
            return None;
        }
        let n = usize::from(n);
        let want = 48 * n
            + if flags & POLICY_AFTER != 0 { 4 } else { 0 }
            + if flags & POLICY_OLDER != 0 { 4 } else { 0 }
            + if flags & POLICY_HASHLOCK != 0 { 33 } else { 0 };
        if rest.len() != want {
            return None;
        }
        let (keys_b, mut rest) = rest.split_at(48 * n);
        let keys = keys_b
            .chunks(48)
            .map(Hash48::from_slice)
            .collect::<Option<Vec<_>>>()?;
        let mut u32_field = |on: bool| -> Option<Option<u32>> {
            if !on {
                return Some(None);
            }
            let (v, r) = rest.split_first_chunk::<4>()?;
            rest = r;
            Some(Some(u32::from_le_bytes(*v)))
        };
        let after = u32_field(flags & POLICY_AFTER != 0)?;
        let older = u32_field(flags & POLICY_OLDER != 0)?;
        let hashlock = if flags & POLICY_HASHLOCK != 0 {
            let (&kind, h) = rest.split_first()?;
            Some((HashKind::from_u8(kind)?, <[u8; 32]>::try_from(h).ok()?))
        } else {
            None
        };
        let leaf = Self {
            k,
            keys,
            after,
            older,
            hashlock,
        };
        leaf.is_valid().then_some(leaf)
    }
}

/// Firmas ML-DSA-87 que verifica el gasto de una entrada, leídas del primer elemento del
/// testigo (la hoja) sin decodificarla: `0x01` → 1; `0x03` → su `k` (tercer byte); cualquier
/// otra cosa → 0. Una hoja mal formada da un número que no importa: la entrada es inválida.
/// Es la base de la regla de costo por firma (C23).
pub fn mldsa_sig_count(leaf: Option<&[u8]>) -> u64 {
    match leaf {
        // EXPERIMENTAL solo-schnorr: la hoja 0x01 no lleva firma ML-DSA.
        Some([0x01, ..]) => 0,
        Some([0x03, _, k, ..]) => u64::from(*k),
        _ => 0,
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

/// Compromiso de una salida con una sola hoja: la raíz es el hash de la hoja y la prueba es
/// vacía.
pub fn single_commitment(a: &Leaf) -> Hash48 {
    a.hash()
}

/// Construye el compromiso de una salida con dos hojas (A y B), el caso estándar.
/// Devuelve (raíz, prueba de A, prueba de B).
pub fn standard_commitment(a: &Leaf, b: &Leaf) -> (Hash48, Vec<Hash48>, Vec<Hash48>) {
    let (ha, hb) = (a.hash(), b.hash());
    (branch(&ha, &hb), vec![hb], vec![ha])
}
