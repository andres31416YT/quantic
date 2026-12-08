//! Índice de bloques: cada encabezado conocido con su altura, trabajo acumulado y estado.
//!
//! Vive en memoria (un encabezado de Quantic ocupa ~150 B; un millón son ~150 MB) y se
//! persiste en la columna `Headers`. Los punteros de salto (*skip list* de Bitcoin Core) dan
//! el ancestro a cualquier altura en O(log n).
use std::collections::HashMap;

use quantic_primitives::{
    BlockHeader, Decodable, Encodable, Hash48,
    encode::{DecodeError, Reader},
};
use ruint::aliases::U256;

/// Bits de estado.
pub mod status {
    /// Encabezado válido (PoW, dificultad, tiempo, checkpoints).
    pub const VALID_HEADER: u8 = 1;
    /// Tenemos el bloque completo.
    pub const HAVE_DATA: u8 = 2;
    /// Se conectó alguna vez sin errores (UTXO y firmas).
    pub const CONNECTED: u8 = 4;
    /// Inválido.
    pub const FAILED: u8 = 8;
    /// Desciende de un bloque inválido.
    pub const FAILED_CHILD: u8 = 16;
    /// Cualquiera de los dos fallos.
    pub const FAILED_MASK: u8 = FAILED | FAILED_CHILD;
    /// Se borraron el bloque y sus datos para deshacer (poda). `HAVE_DATA` sigue puesto: el
    /// bloque se recibió y se validó entero.
    pub const PRUNED: u8 = 32;
}

/// Entrada del índice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockIndexEntry {
    /// Id del bloque.
    pub id: Hash48,
    /// Encabezado.
    pub header: BlockHeader,
    /// Altura.
    pub height: u64,
    /// Trabajo acumulado desde el génesis (incluido).
    pub chainwork: U256,
    /// Bits de [`status`].
    pub status: u8,
    /// Cuándo lo vimos por primera vez (reloj local; para detectar ramas ocultas).
    pub first_seen: u64,
    /// Orden de llegada (desempate entre puntas con el mismo trabajo: gana la primera).
    pub seq: u64,
    /// Tamaño serializado del bloque (0 sin datos).
    pub size: u64,
    /// Suma de vsize de sus transacciones (0 sin datos).
    pub vbytes: u64,
    /// Tarifa base vigente en este bloque (se fija al conectarlo).
    pub base_fee: u64,
    /// ¿Tenemos los datos de este bloque y de todos sus ancestros? (solo en memoria)
    pub chain_data: bool,
    skip: Option<Hash48>,
}

impl BlockIndexEntry {
    /// Entrada nueva sin datos ni estado.
    pub fn new(id: Hash48, header: BlockHeader, height: u64) -> Self {
        Self {
            id,
            header,
            height,
            chainwork: U256::ZERO,
            status: 0,
            first_seen: 0,
            seq: 0,
            size: 0,
            vbytes: 0,
            base_fee: 0,
            chain_data: false,
            skip: None,
        }
    }

    /// ¿Marcado como inválido (él o un ancestro)?
    pub fn failed(&self) -> bool {
        self.status & status::FAILED_MASK != 0
    }

    /// ¿Tiene el bit?
    pub fn has(&self, bit: u8) -> bool {
        self.status & bit != 0
    }

    /// Forma persistida.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(200);
        self.header.encode(&mut v);
        self.height.encode(&mut v);
        v.push(self.status);
        self.first_seen.encode(&mut v);
        self.size.encode(&mut v);
        self.vbytes.encode(&mut v);
        self.base_fee.encode(&mut v);
        v
    }

    /// Lee la forma persistida (sin trabajo acumulado ni salto: los recalcula el índice).
    pub fn from_bytes(id: Hash48, b: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(b);
        let header = BlockHeader::decode(&mut r)?;
        let height = u64::decode(&mut r)?;
        let status = u8::decode(&mut r)?;
        let first_seen = u64::decode(&mut r)?;
        let size = u64::decode(&mut r)?;
        let vbytes = u64::decode(&mut r)?;
        let base_fee = u64::decode(&mut r)?;
        Ok(Self {
            id,
            header,
            height,
            chainwork: U256::ZERO,
            status,
            first_seen,
            seq: 0,
            size,
            vbytes,
            base_fee,
            chain_data: false,
            skip: None,
        })
    }
}

fn invert_lowest_one(n: u64) -> u64 {
    n & n.wrapping_sub(1)
}

/// Altura a la que apunta el salto de un bloque a altura `h` (la misma regla que Core).
pub fn skip_height(h: u64) -> u64 {
    if h < 2 {
        0
    } else if h & 1 == 1 {
        invert_lowest_one(invert_lowest_one(h - 1)) + 1
    } else {
        invert_lowest_one(h)
    }
}

/// Índice.
#[derive(Debug, Default)]
pub struct BlockIndex {
    entries: HashMap<Hash48, BlockIndexEntry>,
    children: HashMap<Hash48, Vec<Hash48>>,
    /// Cadena activa: `active[h]` es el id a la altura `h`.
    active: Vec<Hash48>,
    next_seq: u64,
}

impl BlockIndex {
    /// Vacío.
    pub fn new() -> Self {
        Self::default()
    }

    /// Entradas.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// ¿Vacío?
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Una entrada.
    pub fn get(&self, id: &Hash48) -> Option<&BlockIndexEntry> {
        self.entries.get(id)
    }

    /// Una entrada, mutable.
    pub fn get_mut(&mut self, id: &Hash48) -> Option<&mut BlockIndexEntry> {
        self.entries.get_mut(id)
    }

    /// Todas las entradas.
    pub fn iter(&self) -> impl Iterator<Item = &BlockIndexEntry> {
        self.entries.values()
    }

    /// Hijos conocidos.
    pub fn children(&self, id: &Hash48) -> &[Hash48] {
        self.children.get(id).map_or(&[], Vec::as_slice)
    }

    /// Agrega una entrada cuyo padre ya está (o el génesis, con `prev_block` cero). Calcula
    /// altura, trabajo acumulado, orden y salto. Devuelve `false` si ya estaba o si falta el
    /// padre.
    pub fn insert(&mut self, mut e: BlockIndexEntry, work: U256) -> bool {
        if self.entries.contains_key(&e.id) {
            return false;
        }
        match self.entries.get(&e.header.prev_block) {
            Some(parent) => {
                e.height = parent.height + 1;
                e.chainwork = parent.chainwork.saturating_add(work);
                e.skip = self
                    .ancestor(&parent.id, skip_height(e.height))
                    .map(|a| a.id);
                self.children.entry(parent.id).or_default().push(e.id);
            }
            None if e.header.prev_block == Hash48::ZERO && self.entries.is_empty() => {
                e.height = 0;
                e.chainwork = work;
                e.skip = None;
            }
            None => return false,
        }
        e.seq = self.next_seq;
        self.next_seq += 1;
        self.entries.insert(e.id, e);
        true
    }

    /// Ancestro de `id` a la altura `height` (o él mismo). `None` si `height` es mayor.
    pub fn ancestor(&self, id: &Hash48, height: u64) -> Option<&BlockIndexEntry> {
        let mut walk = self.entries.get(id)?;
        if height > walk.height {
            return None;
        }
        // Atajo: si está en la cadena activa, es un acceso directo.
        if self.is_active(&walk.id) {
            return self.active_at(height);
        }
        while walk.height > height {
            let h = walk.height;
            let hs = skip_height(h);
            let hs_prev = skip_height(h - 1);
            let take_skip = walk.skip.is_some()
                && (hs == height || (hs > height && !(hs_prev + 2 < hs && hs_prev >= height)));
            let next = if take_skip {
                walk.skip
            } else {
                Some(walk.header.prev_block)
            };
            walk = self.entries.get(&next?)?;
        }
        Some(walk)
    }

    /// Último ancestro común de `a` y `b`.
    pub fn find_fork(&self, a: &Hash48, b: &Hash48) -> Option<&BlockIndexEntry> {
        let ea = self.entries.get(a)?;
        let eb = self.entries.get(b)?;
        let h = ea.height.min(eb.height);
        let mut x = self.ancestor(a, h)?;
        let mut y = self.ancestor(b, h)?;
        while x.id != y.id {
            x = self.entries.get(&x.header.prev_block)?;
            y = self.entries.get(&y.header.prev_block)?;
        }
        Some(x)
    }

    /// Id a la altura `h` de la cadena activa.
    pub fn active_at(&self, h: u64) -> Option<&BlockIndexEntry> {
        let id = self.active.get(usize::try_from(h).ok()?)?;
        self.entries.get(id)
    }

    /// Punta activa.
    pub fn tip(&self) -> Option<&BlockIndexEntry> {
        self.entries.get(self.active.last()?)
    }

    /// ¿Está en la cadena activa?
    pub fn is_active(&self, id: &Hash48) -> bool {
        self.entries.get(id).is_some_and(|e| {
            usize::try_from(e.height)
                .ok()
                .and_then(|h| self.active.get(h))
                == Some(id)
        })
    }

    /// Cambia la punta activa (reconstruye solo el tramo que cambió).
    pub fn set_tip(&mut self, id: &Hash48) -> bool {
        let Some(e) = self.entries.get(id) else {
            return false;
        };
        let Ok(len) = usize::try_from(e.height + 1) else {
            return false;
        };
        let mut chain = Vec::new();
        let mut cur = Some(e);
        while let Some(c) = cur {
            let Ok(h) = usize::try_from(c.height) else {
                return false;
            };
            if self.active.get(h) == Some(&c.id) {
                break;
            }
            chain.push(c.id);
            cur = if c.height == 0 {
                None
            } else {
                self.entries.get(&c.header.prev_block)
            };
        }
        let keep = len - chain.len();
        self.active.truncate(keep);
        self.active.extend(chain.into_iter().rev());
        true
    }

    /// Altura de la punta activa.
    pub fn height(&self) -> Option<u64> {
        self.tip().map(|e| e.height)
    }

    /// Localizador desde `id`: los 10 primeros de a uno, después saltos que se duplican, y
    /// siempre el génesis. Como mucho `max` ids.
    pub fn locator(&self, id: &Hash48, max: usize) -> Vec<Hash48> {
        let mut out = Vec::new();
        let Some(e) = self.entries.get(id) else {
            return out;
        };
        let mut h = e.height;
        let mut step = 1u64;
        while out.len() + 1 < max {
            let Some(a) = self.ancestor(id, h) else {
                break;
            };
            out.push(a.id);
            if h == 0 {
                return out;
            }
            if out.len() >= 10 {
                step = step.saturating_mul(2);
            }
            h = h.saturating_sub(step);
        }
        if let Some(g) = self.ancestor(id, 0)
            && out.last() != Some(&g.id)
        {
            out.push(g.id);
        }
        out
    }

    /// Descendientes de `id` (sin incluirlo).
    pub fn descendants(&self, id: &Hash48) -> Vec<Hash48> {
        let mut out = Vec::new();
        let mut stack: Vec<Hash48> = self.children(id).to_vec();
        while let Some(x) = stack.pop() {
            stack.extend_from_slice(self.children(&x));
            out.push(x);
        }
        out
    }

    /// Hojas: entradas sin hijos (las puntas de todas las ramas).
    pub fn leaves(&self) -> Vec<&BlockIndexEntry> {
        self.entries
            .values()
            .filter(|e| self.children(&e.id).is_empty())
            .collect()
    }
}

impl quantic_consensus::timelock::MtpLookup for BlockIndex {
    /// Mediana de los tiempos del ancestro a `height` de `tip` y sus 10 anteriores: la misma
    /// cuenta que hace la cadena para acotar el tiempo de un bloque hijo.
    fn median_time_past(&self, tip: &Hash48, height: u64) -> Option<u64> {
        let mut e = self.ancestor(tip, height)?;
        let mut times = Vec::with_capacity(11);
        loop {
            times.push(e.header.time);
            if times.len() == 11 || e.height == 0 {
                break;
            }
            e = self.get(&e.header.prev_block)?;
        }
        times.sort_unstable();
        times.get(times.len() / 2).copied()
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn entry(id: u64, prev: Hash48) -> BlockIndexEntry {
        let mut h = [0u8; 48];
        h[..8].copy_from_slice(&id.to_le_bytes());
        BlockIndexEntry {
            id: Hash48(h),
            header: BlockHeader {
                version: 1,
                prev_block: prev,
                merkle_root: Hash48::ZERO,
                witness_root: Hash48::ZERO,
                time: id,
                bits: 0,
                nonce: 0,
            },
            height: 0,
            chainwork: U256::ZERO,
            status: status::VALID_HEADER,
            first_seen: 0,
            seq: 0,
            size: 0,
            vbytes: 0,
            base_fee: 0,
            chain_data: false,
            skip: None,
        }
    }

    /// Árbol: cada bloque `i > 0` cuelga de `parents[i] < i`.
    fn tree(parents: &[usize]) -> (BlockIndex, Vec<Hash48>) {
        let mut idx = BlockIndex::new();
        let mut ids = Vec::new();
        for (i, p) in parents.iter().enumerate() {
            let prev = if i == 0 { Hash48::ZERO } else { ids[*p] };
            let e = entry(i as u64 + 1, prev);
            ids.push(e.id);
            assert!(idx.insert(e, U256::from(1u8)));
        }
        (idx, ids)
    }

    fn naive_ancestor(idx: &BlockIndex, id: &Hash48, h: u64) -> Hash48 {
        let mut e = idx.get(id).unwrap();
        while e.height > h {
            e = idx.get(&e.header.prev_block).unwrap();
        }
        e.id
    }

    #[test]
    fn altura_trabajo_y_padre_faltante() {
        let (mut idx, ids) = tree(&[0, 0, 1, 2]);
        assert_eq!(idx.get(&ids[3]).unwrap().height, 3);
        assert_eq!(idx.get(&ids[3]).unwrap().chainwork, U256::from(4u8));
        assert!(
            !idx.insert(entry(99, Hash48([7; 48])), U256::from(1u8)),
            "huérfano"
        );
        assert!(
            !idx.insert(entry(1, Hash48::ZERO), U256::from(1u8)),
            "repetido"
        );
    }

    #[test]
    fn localizador_denso_y_luego_disperso() {
        let parents: Vec<usize> = (0..1000).map(|i: usize| i.saturating_sub(1)).collect();
        let (mut idx, ids) = tree(&parents);
        idx.set_tip(&ids[999]);
        let loc = idx.locator(&ids[999], 101);
        let heights: Vec<u64> = loc.iter().map(|i| idx.get(i).unwrap().height).collect();
        assert_eq!(
            &heights[..11],
            &[999, 998, 997, 996, 995, 994, 993, 992, 991, 990, 988]
        );
        assert_eq!(*heights.last().unwrap(), 0, "termina en el génesis");
        assert!(heights.windows(2).all(|w| w[0] > w[1]));
        assert!(loc.len() < 30);
        assert!(idx.locator(&ids[999], 5).len() <= 5);
    }

    #[test]
    fn punta_activa_y_cambio_de_rama() {
        // 0-1-2-3 y 1-4-5
        let (mut idx, ids) = tree(&[0, 0, 1, 2, 1, 4]);
        idx.set_tip(&ids[3]);
        assert!(idx.is_active(&ids[2]) && !idx.is_active(&ids[4]));
        idx.set_tip(&ids[5]);
        assert!(!idx.is_active(&ids[2]) && idx.is_active(&ids[4]) && idx.is_active(&ids[1]));
        assert_eq!(idx.height(), Some(3));
        assert_eq!(idx.find_fork(&ids[3], &ids[5]).unwrap().id, ids[1]);
        assert_eq!(idx.descendants(&ids[1]).len(), 4);
        assert_eq!(idx.leaves().len(), 2);
    }

    #[test]
    fn persistencia_ida_y_vuelta() {
        let mut e = entry(5, Hash48([1; 48]));
        e.status = status::HAVE_DATA | status::CONNECTED;
        e.first_seen = 123;
        e.size = 400;
        e.vbytes = 300;
        e.base_fee = 7;
        let back = BlockIndexEntry::from_bytes(e.id, &e.to_bytes()).unwrap();
        assert_eq!(back, e);
        assert!(BlockIndexEntry::from_bytes(e.id, &[1, 2]).is_err());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        /// Con saltos o caminando de a uno, el ancestro es el mismo; y el ancestro común
        /// coincide con el ingenuo.
        #[test]
        fn ancestro_y_bifurcacion_como_el_ingenuo(
            raw in prop::collection::vec(any::<prop::sample::Index>(), 1..400),
            picks in prop::collection::vec((any::<prop::sample::Index>(), any::<prop::sample::Index>()), 1..20),
        ) {
            // Sesgo a cadenas largas: el padre es casi siempre el anterior.
            let parents: Vec<usize> = raw.iter().enumerate().map(|(i, r)| {
                if i == 0 { 0 } else if r.index(10) < 8 { i - 1 } else { r.index(i) }
            }).collect();
            let (idx, ids) = tree(&parents);
            for (a, b) in picks {
                let a = ids[a.index(ids.len())];
                let b = ids[b.index(ids.len())];
                let ha = idx.get(&a).unwrap().height;
                for h in [0, ha / 3, ha / 2, ha.saturating_sub(1), ha] {
                    prop_assert_eq!(idx.ancestor(&a, h).unwrap().id, naive_ancestor(&idx, &a, h));
                }
                let mut x = a;
                let mut y = b;
                while x != y {
                    let (ex, ey) = (idx.get(&x).unwrap(), idx.get(&y).unwrap());
                    if ex.height >= ey.height { x = ex.header.prev_block } else { y = ey.header.prev_block }
                }
                prop_assert_eq!(idx.find_fork(&a, &b).unwrap().id, x);
            }
        }
    }
}
