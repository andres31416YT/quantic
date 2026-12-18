//! Mempool. Aplica las reglas de consenso de una transacción suelta **más** reglas de política
//! más estrictas (estándar): un nodo nunca retransmite algo que no minaría.
//!
//! Política al lanzamiento (S12, issue #17):
//! * versión de transacción 1 sin extensiones, o versión 2 con **una sola** extensión, de clase
//!   0x0002 («compromiso L2», QIP-0003) y exactamente 32 B ([`forma_estandar`]); ≤ 100.000
//!   vbytes y hojas conocidas (0x01, 0x02) solamente;
//! * tarifa ≥ base vigente · vsize para cada tx suelta (política; el consenso la cobra al bloque)
//!   y propina ≥ la mínima de retransmisión
//!   ([`MIN_RELAY_TIP`] o la mínima dinámica si la mempool se llenó);
//! * cadenas de tx sin confirmar: ≤ [`MAX_ANCESTORS`] ancestros y ≤ [`MAX_DESCENDANTS`]
//!   descendientes, cada grupo ≤ 101.000 vbytes contando la propia;
//! * **reemplazo por tarifa completo** (full-RBF, sin señal): ver [`Mempool::accept`];
//! * **CPFP**: las plantillas eligen por propina de paquete (la tx con sus ancestros), y un par
//!   padre-hijo se puede aceptar junto aunque el padre solo no llegue a la propina mínima
//!   ([`Mempool::accept_package`]);
//! * **tarifa base**: el consenso la cobra al bloque entero (C10, L2-4), pero una tx suelta la
//!   tiene que pagar por sí misma. Por debajo de la base solo entra un **padre** dentro de un
//!   paquete 1+1 cuyo hijo pague la diferencia (patrón TRUC/v3 de Bitcoin): padre ≤
//!   [`MAX_BELOW_BASE_PARENT_VSIZE`] vbytes y sin padres sin confirmar, un solo hijo, el hijo sin
//!   otros padres sin confirmar y sin hijos propios. Padre e hijo van juntos a la plantilla o no
//!   va ninguno. Sirve para confirmar tx pre-firmadas (canales) aunque la base haya subido;
//! * tope de memoria de 300 MB: sale el paquete (tx + descendientes) de menor propina por vbyte
//!   y la propina mínima sube por encima de lo expulsado; baja a la mitad cada 12 h de bloques.
#![forbid(unsafe_code)]

pub mod estimator;
pub mod persist;

use std::collections::{BTreeSet, HashMap, HashSet};

use quantic_consensus::{
    UtxoView,
    blocksize::tx_cost,
    fees::split_fee,
    timelock::{self, LockPoint, MtpLookup},
    validation::{Coin, check_tx_basic},
};
use quantic_crypto::ids;
use quantic_primitives::{Amount, Block, Encodable, Hash48, OutPoint, Transaction, TxOut};
use quantic_script::{ScriptError, ScriptFlags, verify_input};
use thiserror::Error;

pub use estimator::FeeEstimator;

/// Propina mínima de retransmisión, quanta por vbyte (política).
pub const MIN_RELAY_TIP: u64 = 1;
/// Tope de memoria por defecto.
pub const DEFAULT_MAX_BYTES: usize = 300 * 1024 * 1024;
/// Ancestros sin confirmar por tx, contándola.
pub const MAX_ANCESTORS: usize = 25;
/// vbytes de la tx y sus ancestros sin confirmar.
pub const MAX_ANCESTOR_VSIZE: u64 = 101_000;
/// Descendientes sin confirmar por tx, contándola.
pub const MAX_DESCENDANTS: usize = 25;
/// vbytes de la tx y sus descendientes sin confirmar.
pub const MAX_DESCENDANT_VSIZE: u64 = 101_000;
/// Transacciones que puede desalojar un reemplazo (las que choca y sus descendientes).
pub const MAX_REPLACED: usize = 100;
/// Tamaño máximo de una tx estándar.
pub const MAX_STANDARD_VSIZE: u64 = 100_000;
/// Bloques en que la propina mínima dinámica baja a la mitad (12 h con bloques de 2 min).
pub const ROLLING_HALF_LIFE_BLOCKS: u32 = 360;
/// vbytes máximos de un padre que paga menos que la base (paquete 1+1). Las tx de canal son
/// chicas; el tope impide usar el paquete para meter tx grandes sin pagar.
pub const MAX_BELOW_BASE_PARENT_VSIZE: u64 = 10_000;
/// Las tasas internas van en milésimas de quanta por vbyte.
const SCALE: u64 = 1_000;

/// ¿Versión y extensiones estándar? Solo dos formas (política; el consenso acepta más):
///
/// * versión 1 sin extensiones;
/// * versión 2 con **exactamente una** extensión, de clase
///   [`EXT_COMPROMISO_L2`](quantic_primitives::tx::EXT_COMPROMISO_L2) («compromiso L2»,
///   QIP-0003) y exactamente [`COMPROMISO_L2_BYTES`](quantic_primitives::tx::COMPROMISO_L2_BYTES)
///   de datos.
///
/// Todo lo demás (versión 0 o ≥ 3, versión 2 sin extensiones o con otra clase, otro largo o más
/// de una) sigue sin retransmitirse ni ir a plantillas. No hay descuento: la extensión pesa
/// completa en vsize (C24) y paga su tarifa como cualquier byte. Vale igual en todas las redes.
pub fn forma_estandar(tx: &Transaction) -> bool {
    use quantic_primitives::tx::{COMPROMISO_L2_BYTES, EXT_COMPROMISO_L2};
    match tx.version {
        1 => tx.extensions.is_empty(),
        2 => matches!(
            tx.extensions.as_slice(),
            [e] if e.kind == EXT_COMPROMISO_L2 && e.data.len() == COMPROMISO_L2_BYTES
        ),
        _ => false,
    }
}

/// Motivo de rechazo.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MempoolError {
    /// Ya está.
    #[error("ya está en la mempool")]
    Duplicate,
    /// No estándar (política).
    #[error("no estándar: {0}")]
    NonStandard(&'static str),
    /// Inválida por consenso sin mirar el UTXO (entradas repetidas, salidas mal formadas).
    #[error("inválida: {0}")]
    Invalid(&'static str),
    /// Gasta lo mismo que otra tx de la mempool y no cumple las reglas de reemplazo.
    #[error("reemplazo rechazado: {0}")]
    Replacement(&'static str),
    /// Entrada desconocida.
    #[error("entrada faltante")]
    MissingInput,
    /// Gasta una coinbase que todavía no maduró.
    #[error("coinbase inmadura")]
    Immature,
    /// No sería final en el próximo bloque (`lock_time`). Puede serlo más adelante: no se
    /// castiga a quien la manda.
    #[error("transacción no final")]
    NonFinal,
    /// Una entrada no cumpliría su bloqueo relativo en el próximo bloque. Tampoco se castiga.
    #[error("bloqueo relativo no cumplido")]
    SequenceLock,
    /// No paga la tarifa base. Para una tx suelta es política: en un bloque, otra tx puede
    /// cubrirla (C10). Un padre así entra con un hijo que pague la diferencia.
    #[error("tarifa por debajo de la base")]
    LowFee,
    /// Paga la base pero la propina no llega a la mínima de retransmisión.
    #[error("propina por debajo de la mínima")]
    LowTip,
    /// Demasiados ancestros o descendientes sin confirmar.
    #[error("cadena sin confirmar demasiado larga: {0}")]
    TooLong(&'static str),
    /// Paquete mal armado.
    #[error("paquete inválido: {0}")]
    Package(&'static str),
    /// Firma inválida.
    #[error("firma inválida")]
    BadSignature,
    /// Mempool llena y la tx paga menos que lo que habría que sacar.
    #[error("mempool llena")]
    Full,
}

impl MempoolError {
    /// ¿Inválida por consenso (y no solo por política)? Un par que la retransmite se castiga.
    /// Una coinbase inmadura no cuenta: madura sola, o se vuelve válida tras una reorganización.
    pub fn is_consensus_invalid(&self) -> bool {
        matches!(self, MempoolError::BadSignature | MempoolError::Invalid(_))
    }
}

/// Datos de la cadena con que se valida: los del **próximo** bloque sobre la punta.
#[derive(Clone, Copy)]
pub struct AcceptCtx<'a> {
    /// Tarifa base del próximo bloque.
    pub base_fee: u64,
    /// Altura del próximo bloque.
    pub next_height: u64,
    /// Madurez de la coinbase (parámetro de la red).
    pub coinbase_maturity: u64,
    /// Punta de la cadena activa (padre del próximo bloque).
    pub tip: Hash48,
    /// MTP del próximo bloque (mediana de la punta y sus 10 anteriores).
    pub median_time_past: u64,
    /// MTP de bloques anteriores, para los bloqueos relativos por tiempo.
    pub mtp: Option<&'a dyn MtpLookup>,
}

impl std::fmt::Debug for AcceptCtx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcceptCtx")
            .field("base_fee", &self.base_fee)
            .field("next_height", &self.next_height)
            .field("coinbase_maturity", &self.coinbase_maturity)
            .field("tip", &self.tip)
            .field("median_time_past", &self.median_time_past)
            .finish_non_exhaustive()
    }
}

impl AcceptCtx<'_> {
    fn lock_point(&self) -> LockPoint<'_> {
        LockPoint {
            prev: self.tip,
            height: self.next_height,
            mtp: self.median_time_past,
            lookup: self.mtp,
        }
    }

    /// ¿Entraría `tx` en el próximo bloque según sus bloqueos por tiempo? `coin_heights`: la
    /// altura de cada moneda gastada (las de la mempool cuentan como del próximo bloque).
    fn timelocks(&self, tx: &Transaction, coin_heights: &[u64]) -> Result<(), MempoolError> {
        if !timelock::is_final(tx, self.next_height, self.median_time_past) {
            return Err(MempoolError::NonFinal);
        }
        if !timelock::sequence_locks_ok(tx, coin_heights, &self.lock_point()) {
            return Err(MempoolError::SequenceLock);
        }
        Ok(())
    }
}

/// Entrada de la mempool.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Transacción.
    pub tx: Transaction,
    /// Bytes reales.
    pub size: usize,
    /// Costo en el bloque (C23): los bytes, o firmas ML-DSA-87 × `MLDSA_SIG_COST` si es más.
    pub cost: usize,
    /// vbytes.
    pub vsize: u64,
    /// Propina total (tarifa − base · vsize al aceptarla). Un padre por debajo de la base
    /// tiene 0; su hijo, la suya menos lo que le falta al padre.
    pub tip: u64,
    /// Lo que le faltaba a este padre para pagar su base al aceptarlo (0 si la paga).
    pub deficit: u64,
    /// Padre por debajo de la base que esta tx paga, si lo hay.
    pub sponsor_of: Option<Hash48>,
    /// Tarifa total (base + propina).
    pub fee: u64,
    /// wtxid (con testigos): identifica la tx en la retransmisión.
    pub wtxid: Hash48,
    /// Altura de la punta al entrar.
    pub height: u64,
    parents: HashSet<Hash48>,
    children: HashSet<Hash48>,
    /// (cantidad, vbytes, propina) de la tx con sus ancestros.
    anc: (usize, u64, u64),
    /// (cantidad, vbytes, propina) de la tx con sus descendientes.
    desc: (usize, u64, u64),
}

impl Entry {
    /// Propina por vbyte.
    pub fn tip_rate(&self) -> u64 {
        self.tip / self.vsize.max(1)
    }
    /// Ancestros sin confirmar, contándola.
    pub fn ancestor_count(&self) -> usize {
        self.anc.0
    }
    /// Descendientes sin confirmar, contándola.
    pub fn descendant_count(&self) -> usize {
        self.desc.0
    }
    fn desc_score(&self) -> u64 {
        rate(self.desc.2, self.desc.1)
    }
}

fn rate(tip: u64, vsize: u64) -> u64 {
    let r = u128::from(tip) * u128::from(SCALE) / u128::from(vsize.max(1));
    u64::try_from(r).unwrap_or(u64::MAX)
}

/// Tx validada sin firmas, lista para entrar.
struct Checked {
    tx: Transaction,
    id: Hash48,
    size: usize,
    cost: usize,
    vsize: u64,
    fee: u64,
    tip: u64,
    deficit: u64,
    sponsor_of: Option<Hash48>,
    spent: Vec<TxOut>,
    parents: HashSet<Hash48>,
    conflicts: HashSet<Hash48>,
}

/// Mempool.
pub struct Mempool {
    entries: HashMap<Hash48, Entry>,
    by_desc: BTreeSet<(u64, Hash48)>,
    spends: HashMap<OutPoint, Hash48>,
    by_wtxid: HashMap<Hash48, Hash48>,
    bytes: usize,
    max_bytes: usize,
    rolling_min: f64,
    estimator: FeeEstimator,
    /// txid aceptados desde el último [`Mempool::take_accepted`], solo si se pidió con
    /// [`Mempool::log_accepted`] (para `txnotify`).
    accepted: Option<std::collections::VecDeque<Hash48>>,
}

/// Tope del registro de aceptadas: si nadie lo retira, se descartan las más viejas.
pub const MAX_ACCEPTED_LOG: usize = 100_000;

impl Default for Mempool {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_BYTES)
    }
}

impl Mempool {
    /// Mempool vacía.
    pub fn new(max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            by_desc: BTreeSet::new(),
            spends: HashMap::new(),
            by_wtxid: HashMap::new(),
            bytes: 0,
            max_bytes,
            rolling_min: 0.0,
            estimator: FeeEstimator::default(),
            accepted: None,
        }
    }

    /// Enciende o apaga el registro de tx aceptadas (apagado por defecto: sin costo).
    pub fn log_accepted(&mut self, on: bool) {
        self.accepted = on.then(Default::default);
    }

    /// Retira los txid aceptados desde la última vez (vacío si el registro está apagado).
    pub fn take_accepted(&mut self) -> Vec<Hash48> {
        self.accepted
            .as_mut()
            .map(|l| l.drain(..).collect())
            .unwrap_or_default()
    }

    /// Número de transacciones.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// ¿Vacía?
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Vacía la mempool (mantiene el tope y el estimador).
    pub fn clear(&mut self) {
        let est = std::mem::take(&mut self.estimator);
        *self = Self::new(self.max_bytes);
        self.estimator = est;
    }

    /// Bytes ocupados.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Estimador de tarifas.
    pub fn estimator(&self) -> &FeeEstimator {
        &self.estimator
    }

    /// Estimador de tarifas (para cargarlo de disco).
    pub fn estimator_mut(&mut self) -> &mut FeeEstimator {
        &mut self.estimator
    }

    /// Propina mínima por vbyte para entrar ahora (la de retransmisión o la dinámica).
    pub fn min_tip_rate(&self) -> u64 {
        let dynamic = (self.rolling_min / SCALE as f64).ceil() as u64;
        dynamic.max(MIN_RELAY_TIP)
    }

    fn min_rate_scaled(&self) -> u64 {
        (MIN_RELAY_TIP * SCALE).max(self.rolling_min.ceil() as u64)
    }

    /// Entrada por txid.
    pub fn get(&self, txid: &Hash48) -> Option<&Entry> {
        self.entries.get(txid)
    }

    /// Entrada por wtxid.
    pub fn get_by_wtxid(&self, wtxid: &Hash48) -> Option<&Entry> {
        self.by_wtxid.get(wtxid).and_then(|id| self.entries.get(id))
    }

    /// ¿Está esa wtxid?
    pub fn contains_wtxid(&self, wtxid: &Hash48) -> bool {
        self.by_wtxid.contains_key(wtxid)
    }

    /// Todas las entradas, sin orden (para armar bloques compactos).
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }

    /// Las transacciones con su altura de entrada, **cada padre antes que sus hijos** (para
    /// guardarlas en `mempool.dat`). Un hijo tiene siempre más ancestros sin confirmar que
    /// cada uno de sus padres, así que ordenar por cantidad de ancestros alcanza; el txid
    /// desempata para que el orden sea determinista.
    pub fn snapshot(&self) -> Vec<(Transaction, u64)> {
        let mut v: Vec<(&Hash48, &Entry)> = self.entries.iter().collect();
        v.sort_by(|(a, x), (b, y)| x.anc.0.cmp(&y.anc.0).then(a.cmp(b)));
        v.into_iter()
            .map(|(_, e)| (e.tx.clone(), e.height))
            .collect()
    }

    /// Devuelve a una tx recargada de `mempool.dat` su altura de entrada original, si es
    /// anterior a la de ahora: recargarla no la rejuvenece.
    pub fn restore_entry_height(&mut self, id: &Hash48, height: u64) {
        if let Some(e) = self.entries.get_mut(id) {
            e.height = e.height.min(height);
        }
    }

    fn ancestors(&self, id: &Hash48) -> HashSet<Hash48> {
        let mut out = HashSet::new();
        let mut stack: Vec<Hash48> = self
            .entries
            .get(id)
            .map(|e| e.parents.iter().copied().collect())
            .unwrap_or_default();
        while let Some(p) = stack.pop() {
            if out.insert(p)
                && let Some(e) = self.entries.get(&p)
            {
                stack.extend(e.parents.iter().copied());
            }
        }
        out
    }

    fn descendants(&self, id: &Hash48) -> HashSet<Hash48> {
        let mut out = HashSet::new();
        let mut stack: Vec<Hash48> = self
            .entries
            .get(id)
            .map(|e| e.children.iter().copied().collect())
            .unwrap_or_default();
        while let Some(c) = stack.pop() {
            if out.insert(c)
                && let Some(e) = self.entries.get(&c)
            {
                stack.extend(e.children.iter().copied());
            }
        }
        out
    }

    /// Recalcula los agregados de ancestros y descendientes de `id`.
    fn recompute(&mut self, id: &Hash48) {
        let sum = |set: &HashSet<Hash48>, me: &Entry| {
            set.iter().filter_map(|x| self.entries.get(x)).fold(
                (1usize, me.vsize, me.tip),
                |a, e| {
                    (
                        a.0 + 1,
                        a.1.saturating_add(e.vsize),
                        a.2.saturating_add(e.tip),
                    )
                },
            )
        };
        let Some(me) = self.entries.get(id) else {
            return;
        };
        let anc = sum(&self.ancestors(id), me);
        let desc = sum(&self.descendants(id), me);
        let old = me.desc_score();
        self.by_desc.remove(&(old, *id));
        if let Some(e) = self.entries.get_mut(id) {
            e.anc = anc;
            e.desc = desc;
            let s = e.desc_score();
            self.by_desc.insert((s, *id));
        }
    }

    /// Valida sin firmas. `pkg_parent`: padre del mismo paquete que todavía no está.
    fn check(
        &self,
        tx: Transaction,
        view: &impl UtxoView,
        ctx: &AcceptCtx,
        pkg_parent: Option<(&Hash48, &Transaction)>,
    ) -> Result<Checked, MempoolError> {
        let id = ids::txid(&tx);
        if self.entries.contains_key(&id) {
            return Err(MempoolError::Duplicate);
        }
        // Versión ≥ 2 o extensiones (L2-5): válidas en consenso, pero ni se retransmiten ni van
        // a plantillas salvo la forma que activa un QIP (hoy solo QIP-0003).
        if !forma_estandar(&tx) || tx.is_coinbase() {
            return Err(MempoolError::NonStandard("versión, extensiones o coinbase"));
        }
        check_tx_basic(&tx).map_err(|_| MempoolError::Invalid("entradas o salidas"))?;
        if !timelock::is_final(&tx, ctx.next_height, ctx.median_time_past) {
            return Err(MempoolError::NonFinal);
        }
        let vsize = tx.vsize() as u64;
        if vsize > MAX_STANDARD_VSIZE {
            return Err(MempoolError::NonStandard("demasiado grande"));
        }
        let mut spent: Vec<TxOut> = Vec::with_capacity(tx.inputs.len());
        let mut parents = HashSet::new();
        let mut conflicts = HashSet::new();
        let mut in_sum = Amount::ZERO;
        let mut coin_heights = Vec::with_capacity(tx.inputs.len());
        for i in &tx.inputs {
            if let Some(c) = self.spends.get(&i.prevout) {
                conflicts.insert(*c);
            }
            // Una moneda sin confirmar entraría, como pronto, en el próximo bloque.
            let out = if let Some(p) = self.entries.get(&i.prevout.txid) {
                parents.insert(i.prevout.txid);
                coin_heights.push(ctx.next_height);
                p.tx.outputs.get(i.prevout.vout as usize).cloned()
            } else if let Some((pid, ptx)) = pkg_parent.filter(|(p, _)| **p == i.prevout.txid) {
                parents.insert(*pid);
                coin_heights.push(ctx.next_height);
                ptx.outputs.get(i.prevout.vout as usize).cloned()
            } else {
                match view.coin(&i.prevout) {
                    Some(Coin {
                        out,
                        height,
                        coinbase,
                    }) => {
                        if coinbase
                            && ctx.next_height < height.saturating_add(ctx.coinbase_maturity)
                        {
                            return Err(MempoolError::Immature);
                        }
                        coin_heights.push(height);
                        Some(out)
                    }
                    None => None,
                }
            };
            let out = out.ok_or(MempoolError::MissingInput)?;
            in_sum = in_sum
                .checked_add(out.value)
                .ok_or(MempoolError::Invalid("montos"))?;
            spent.push(out);
        }
        ctx.timelocks(&tx, &coin_heights)?;
        let out_sum = tx
            .outputs
            .iter()
            .try_fold(Amount::ZERO, |a, o| a.checked_add(o.value))
            .ok_or(MempoolError::Invalid("montos"))?;
        let fee = in_sum
            .checked_sub(out_sum)
            .ok_or(MempoolError::Invalid("gasta más de lo que tiene"))?;
        let (mut tip, deficit) = match split_fee(fee.0, vsize, ctx.base_fee) {
            Some((_, t)) => (t, 0),
            None => {
                let base = vsize
                    .checked_mul(ctx.base_fee)
                    .ok_or(MempoolError::LowFee)?;
                (0, base - fee.0)
            }
        };
        // Padres en la mempool de un paquete por debajo de la base (TRUC 1+1).
        let mut sponsor_of = None;
        for pid in &parents {
            let Some(pe) = self.entries.get(pid) else {
                continue;
            };
            if pe.sponsor_of.is_some() {
                return Err(MempoolError::Package(
                    "el hijo de un padre por debajo de la base no puede tener hijos",
                ));
            }
            if pe.deficit > 0 {
                if parents.len() != 1 {
                    return Err(MempoolError::Package(
                        "con un padre por debajo de la base, ningún otro padre sin confirmar",
                    ));
                }
                if pe.children.iter().any(|ch| !conflicts.contains(ch)) {
                    return Err(MempoolError::Package(
                        "el padre por debajo de la base ya tiene hijo",
                    ));
                }
                if deficit > 0 {
                    return Err(MempoolError::LowFee);
                }
                tip = tip.checked_sub(pe.deficit).ok_or(MempoolError::LowFee)?;
                sponsor_of = Some(*pid);
            }
        }
        Ok(Checked {
            size: tx.to_bytes().len(),
            cost: usize::try_from(tx_cost(&tx)).unwrap_or(usize::MAX),
            fee: fee.0,
            tip,
            deficit,
            sponsor_of,
            vsize,
            spent,
            parents,
            conflicts,
            id,
            tx,
        })
    }

    fn verify_sigs(c: &Checked) -> Result<(), MempoolError> {
        let flags = ScriptFlags {
            recovery_active: false,
            discourage_unknown_leaf: true,
        };
        for idx in 0..c.tx.inputs.len() {
            verify_input(&c.tx, idx, &c.spent, flags).map_err(|e| match e {
                // Válida en consenso (soft fork futuro): no se retransmite, pero no se castiga.
                ScriptError::NonStandardLeaf => MempoolError::NonStandard("versión de hoja"),
                _ => MempoolError::BadSignature,
            })?;
        }
        Ok(())
    }

    /// Ancestros (en la mempool) que tendría una tx con esos padres.
    fn ancestors_of_parents(&self, parents: &HashSet<Hash48>) -> HashSet<Hash48> {
        let mut out = HashSet::new();
        for p in parents {
            if self.entries.contains_key(p) {
                out.insert(*p);
                out.extend(self.ancestors(p));
            }
        }
        out
    }

    /// Topes de ancestros y descendientes para una tx nueva de `vsize` con esos ancestros
    /// (`extra` = ancestros que todavía no están: el padre de un paquete).
    fn check_limits(
        &self,
        anc: &HashSet<Hash48>,
        vsize: u64,
        extra: (usize, u64),
    ) -> Result<(), MempoolError> {
        let in_pool: Vec<&Entry> = anc.iter().filter_map(|a| self.entries.get(a)).collect();
        let count = 1 + extra.0 + in_pool.len();
        let total = in_pool.iter().fold(vsize.saturating_add(extra.1), |s, e| {
            s.saturating_add(e.vsize)
        });
        if count > MAX_ANCESTORS || total > MAX_ANCESTOR_VSIZE {
            return Err(MempoolError::TooLong("ancestros"));
        }
        for e in in_pool {
            if e.desc.0 + 1 + extra.0 > MAX_DESCENDANTS
                || e.desc.1.saturating_add(vsize).saturating_add(extra.1) > MAX_DESCENDANT_VSIZE
            {
                return Err(MempoolError::TooLong("descendientes"));
            }
        }
        Ok(())
    }

    /// Valida y acepta una transacción.
    ///
    /// **Reemplazo (full-RBF).** Si gasta algo que ya gasta otra tx de la mempool, entra en su
    /// lugar solo si:
    /// 1. desaloja ≤ [`MAX_REPLACED`] tx (las que choca y sus descendientes);
    /// 2. no gasta salidas de lo que desaloja;
    /// 3. no agrega entradas sin confirmar nuevas: cada padre en la mempool ya era padre de
    ///    alguna de las que choca;
    /// 4. su propina total ≥ la de todo lo desalojado + [`MIN_RELAY_TIP`] · su vsize (paga
    ///    su propio ancho de banda);
    /// 5. su propina por vbyte es mayor que la de cada tx con la que choca.
    pub fn accept(
        &mut self,
        tx: Transaction,
        view: &impl UtxoView,
        ctx: &AcceptCtx,
    ) -> Result<Hash48, MempoolError> {
        let c = self.check(tx, view, ctx, None)?;
        // Suelta, paga su base (un padre por debajo de ella solo entra con `accept_package`).
        if c.deficit > 0 {
            return Err(MempoolError::LowFee);
        }
        if rate(c.tip, c.vsize) < self.min_rate_scaled() {
            return Err(MempoolError::LowTip);
        }
        let evict = self.replacement(&c)?;
        let anc = self.ancestors_of_parents(&c.parents);
        self.check_limits(&anc, c.vsize, (0, 0))?;
        Self::verify_sigs(&c)?;
        // Si reemplaza al hijo de un padre por debajo de la base y paga a ese mismo padre, el
        // padre se queda.
        for id in &evict {
            self.remove_keep(id, true, c.sponsor_of);
        }
        let id = c.id;
        self.insert(c, ctx.next_height.saturating_sub(1));
        self.trim();
        if self.entries.contains_key(&id) {
            Ok(id)
        } else {
            Err(MempoolError::Full)
        }
    }

    /// Reglas de reemplazo. Devuelve lo que hay que desalojar.
    fn replacement(&self, c: &Checked) -> Result<HashSet<Hash48>, MempoolError> {
        if c.conflicts.is_empty() {
            return Ok(HashSet::new());
        }
        let mut evict = HashSet::new();
        for x in &c.conflicts {
            evict.insert(*x);
            evict.extend(self.descendants(x));
            if evict.len() > MAX_REPLACED {
                return Err(MempoolError::Replacement("desaloja más de 100"));
            }
        }
        if c.parents.iter().any(|p| evict.contains(p)) {
            return Err(MempoolError::Replacement("gasta lo que reemplaza"));
        }
        let old_parents: HashSet<Hash48> = c
            .conflicts
            .iter()
            .filter_map(|x| self.entries.get(x))
            .flat_map(|e| e.parents.iter().copied())
            .collect();
        if c.parents.iter().any(|p| !old_parents.contains(p)) {
            return Err(MempoolError::Replacement("entrada sin confirmar nueva"));
        }
        let evicted_tip = evict
            .iter()
            .filter_map(|x| self.entries.get(x))
            .fold(0u64, |s, e| s.saturating_add(e.tip));
        let need = evicted_tip.saturating_add(MIN_RELAY_TIP.saturating_mul(c.vsize));
        if c.tip < need {
            return Err(MempoolError::Replacement("propina total insuficiente"));
        }
        let my_rate = rate(c.tip, c.vsize);
        if c.conflicts
            .iter()
            .filter_map(|x| self.entries.get(x))
            .any(|e| rate(e.tip, e.vsize) >= my_rate)
        {
            return Err(MempoolError::Replacement("propina por vbyte no mayor"));
        }
        Ok(evict)
    }

    /// Acepta un padre y su hijo juntos (CPFP 1+1): el padre puede tener una propina por debajo
    /// de la mínima si la del par alcanza. El padre puede pagar incluso **menos que su base** si
    /// el hijo paga la diferencia (L2-4, TRUC 1+1): padre ≤ [`MAX_BELOW_BASE_PARENT_VSIZE`]
    /// vbytes y sin padres sin confirmar, y el hijo sin otros padres sin confirmar. El hijo
    /// paga siempre su propia base. El padre no puede reemplazar nada; el hijo debe gastar al
    /// padre.
    pub fn accept_package(
        &mut self,
        parent: Transaction,
        child: Transaction,
        view: &impl UtxoView,
        ctx: &AcceptCtx,
    ) -> Result<(Hash48, Hash48), MempoolError> {
        let pid = ids::txid(&parent);
        if self.entries.contains_key(&pid) {
            let cid = self.accept(child, view, ctx)?;
            return Ok((pid, cid));
        }
        if !child.inputs.iter().any(|i| i.prevout.txid == pid) {
            return Err(MempoolError::Package("el hijo no gasta al padre"));
        }
        let p = self.check(parent, view, ctx, None)?;
        if !p.conflicts.is_empty() {
            return Err(MempoolError::Package("el padre choca con la mempool"));
        }
        let mut c = self.check(child, view, ctx, Some((&pid, &p.tx)))?;
        if !c.conflicts.is_empty() {
            return Err(MempoolError::Package("el hijo choca con la mempool"));
        }
        if c.deficit > 0 {
            return Err(MempoolError::LowFee);
        }
        if p.deficit > 0 {
            if p.vsize > MAX_BELOW_BASE_PARENT_VSIZE {
                return Err(MempoolError::Package(
                    "padre por debajo de la base de más de 10 000 vbytes",
                ));
            }
            if !p.parents.is_empty() {
                return Err(MempoolError::Package(
                    "padre por debajo de la base con padres sin confirmar",
                ));
            }
            if c.parents.len() != 1 {
                return Err(MempoolError::Package(
                    "el hijo de un padre por debajo de la base tiene otros padres sin confirmar",
                ));
            }
            // Σ tarifa ≥ base · Σ vsize: el hijo cubre lo que le falta al padre.
            c.tip = c.tip.checked_sub(p.deficit).ok_or(MempoolError::LowFee)?;
            c.sponsor_of = Some(pid);
        }
        let pkg_rate = rate(c.tip.saturating_add(p.tip), c.vsize.saturating_add(p.vsize));
        if pkg_rate < self.min_rate_scaled() {
            return Err(MempoolError::LowTip);
        }
        let p_anc = self.ancestors_of_parents(&p.parents);
        self.check_limits(&p_anc, p.vsize, (0, 0))?;
        let mut c_parents = c.parents.clone();
        c_parents.remove(&pid);
        let mut c_anc = self.ancestors_of_parents(&c_parents);
        c_anc.extend(p_anc);
        self.check_limits(&c_anc, c.vsize, (1, p.vsize))?;
        Self::verify_sigs(&p)?;
        Self::verify_sigs(&c)?;
        let cid = c.id;
        let h = ctx.next_height.saturating_sub(1);
        self.insert(p, h);
        self.insert(c, h);
        self.trim();
        if self.entries.contains_key(&pid) && self.entries.contains_key(&cid) {
            Ok((pid, cid))
        } else {
            Err(MempoolError::Full)
        }
    }

    fn insert(&mut self, c: Checked, height: u64) {
        let id = c.id;
        if let Some(l) = self.accepted.as_mut() {
            l.push_back(id);
            if l.len() > MAX_ACCEPTED_LOG {
                l.pop_front();
            }
        }
        let wtxid = ids::wtxid(&c.tx);
        // Hijos que ya estaban (tx que vuelve de un bloque deshecho).
        let children: HashSet<Hash48> = (0..c.tx.outputs.len())
            .filter_map(|v| {
                self.spends
                    .get(&OutPoint {
                        txid: id,
                        vout: v as u32,
                    })
                    .copied()
            })
            .collect();
        for i in &c.tx.inputs {
            self.spends.insert(i.prevout, id);
        }
        for p in &c.parents {
            if let Some(e) = self.entries.get_mut(p) {
                e.children.insert(id);
            }
        }
        for ch in &children {
            if let Some(e) = self.entries.get_mut(ch) {
                e.parents.insert(id);
            }
        }
        self.bytes += c.size;
        self.by_wtxid.insert(wtxid, id);
        let rate_now = c.tip / c.vsize.max(1);
        let e = Entry {
            size: c.size,
            cost: c.cost,
            vsize: c.vsize,
            tip: c.tip,
            deficit: c.deficit,
            sponsor_of: c.sponsor_of,
            fee: c.fee,
            wtxid,
            height,
            anc: (1, c.vsize, c.tip),
            desc: (1, c.vsize, c.tip),
            parents: c.parents,
            children,
            tx: c.tx,
        };
        self.by_desc.insert((e.desc_score(), id));
        self.entries.insert(id, e);
        let mut affected = self.ancestors(&id);
        affected.extend(self.descendants(&id));
        affected.insert(id);
        for a in affected {
            self.recompute(&a);
        }
        self.estimator.track(id, height, rate_now);
    }

    /// Saca `id`. `with_descendants`: también sus descendientes (desalojo, reemplazo,
    /// conflicto); si no, es una tx minada y sus descendientes se quedan.
    fn remove_one(&mut self, id: &Hash48, with_descendants: bool) {
        self.remove_keep(id, with_descendants, None);
    }

    /// Como [`Self::remove_one`]. Además, un padre por debajo de la base que se queda sin el
    /// hijo que lo pagaba sale también, salvo `keep` (un reemplazo de ese hijo que lo paga); y
    /// si el que sale es el padre (minado), su hijo recupera la propina que le cubría.
    fn remove_keep(&mut self, id: &Hash48, with_descendants: bool, keep: Option<Hash48>) {
        let mut gone: HashSet<Hash48> = HashSet::from([*id]);
        if with_descendants {
            gone.extend(self.descendants(id));
        }
        let mut affected = HashSet::new();
        for g in &gone {
            affected.extend(self.ancestors(g));
            affected.extend(self.descendants(g));
        }
        let mut orphaned = Vec::new();
        for g in &gone {
            let Some(e) = self.entries.remove(g) else {
                continue;
            };
            if let Some(pid) = e.sponsor_of
                && !gone.contains(&pid)
                && Some(pid) != keep
            {
                orphaned.push(pid);
            }
            if e.deficit > 0 {
                for ch in &e.children {
                    if let Some(ce) = self.entries.get_mut(ch)
                        && ce.sponsor_of == Some(*g)
                    {
                        ce.tip = ce.tip.saturating_add(e.deficit);
                        ce.sponsor_of = None;
                    }
                }
            }
            self.by_desc.remove(&(e.desc_score(), *g));
            for i in &e.tx.inputs {
                if self.spends.get(&i.prevout) == Some(g) {
                    self.spends.remove(&i.prevout);
                }
            }
            for p in &e.parents {
                if let Some(pe) = self.entries.get_mut(p) {
                    pe.children.remove(g);
                }
            }
            for c in &e.children {
                if let Some(ce) = self.entries.get_mut(c) {
                    ce.parents.remove(g);
                }
            }
            self.by_wtxid.remove(&e.wtxid);
            self.bytes -= e.size;
            self.estimator.forget(g);
        }
        for a in affected.difference(&gone) {
            self.recompute(a);
        }
        for pid in orphaned {
            self.remove_keep(&pid, true, None);
        }
    }

    /// Quita una transacción y sus descendientes.
    pub fn remove(&mut self, id: &Hash48) {
        self.remove_one(id, true);
    }

    /// Hasta que entre en el tope: sale el paquete de menor propina por vbyte (la tx con sus
    /// descendientes) y la mínima dinámica sube por encima de lo que salió.
    fn trim(&mut self) {
        while self.bytes > self.max_bytes {
            let Some(&(score, worst)) = self.by_desc.iter().next() else {
                break;
            };
            let floor = (score + MIN_RELAY_TIP * SCALE) as f64;
            if floor > self.rolling_min {
                self.rolling_min = floor;
            }
            self.remove_one(&worst, true);
        }
    }

    /// Bloque conectado a la altura `height`: salen las tx minadas (registrándolas en el
    /// estimador), las que gastan algo que el bloque gastó (con sus descendientes) y la
    /// propina mínima dinámica decae.
    pub fn remove_for_block(&mut self, b: &Block, height: u64) {
        self.estimator.begin_block(height);
        for tx in b.txs.iter().skip(1) {
            let id = ids::txid(tx);
            if self.entries.contains_key(&id) {
                self.estimator.mined(&id, height);
                self.remove_one(&id, false);
            }
            for i in &tx.inputs {
                if let Some(other) = self.spends.get(&i.prevout).copied() {
                    self.remove_one(&other, true);
                }
            }
        }
        self.rolling_min *= 0.5f64.powf(1.0 / f64::from(ROLLING_HALF_LIFE_BLOCKS));
        if self.rolling_min < (MIN_RELAY_TIP * SCALE) as f64 / 2.0 {
            self.rolling_min = 0.0;
        }
    }

    /// Después de una reorganización: saca lo que ya no vale contra el estado nuevo (entradas
    /// que desaparecieron, coinbase que dejó de estar madura, o bloqueos por tiempo que la
    /// cadena nueva, más corta o con otros tiempos, todavía no cumple), con sus descendientes.
    pub fn revalidate(&mut self, view: &impl UtxoView, ctx: &AcceptCtx) {
        let bad: Vec<Hash48> = self
            .entries
            .iter()
            .filter(|(_, e)| {
                let mut heights = Vec::with_capacity(e.tx.inputs.len());
                for i in &e.tx.inputs {
                    if self.entries.contains_key(&i.prevout.txid) {
                        heights.push(ctx.next_height);
                        continue;
                    }
                    match view.coin(&i.prevout) {
                        None => return true,
                        Some(c) => {
                            if c.coinbase
                                && ctx.next_height < c.height.saturating_add(ctx.coinbase_maturity)
                            {
                                return true;
                            }
                            heights.push(c.height);
                        }
                    }
                }
                ctx.timelocks(&e.tx, &heights).is_err()
            })
            .map(|(id, _)| *id)
            .collect();
        for id in bad {
            self.remove_one(&id, true);
        }
    }

    /// Elige transacciones para una plantilla de bloque por **propina de paquete**: la tx con
    /// sus ancestros todavía no elegidos, mayor propina por vbyte primero (así un hijo con
    /// propina alta arrastra a su padre: CPFP). Sin pasar de `max_bytes` **de costo** (C23: los
    /// bytes, con el mínimo por firma ML-DSA-87, igual que el consenso) y solo tx que pagan la
    /// base `base_fee` vigente (pudo subir después de aceptarlas): una que no la paga se queda
    /// afuera con todos sus descendientes. Un padre por debajo de la base va solo con su hijo y
    /// si entre los dos la pagan. Salen en orden: cada padre antes que sus hijos.
    pub fn select(&self, max_bytes: usize, base_fee: u64) -> Vec<Transaction> {
        // Fuera: las que no pagan la base y sus descendientes. Un padre por debajo de la base
        // y su hijo se miran juntos: Σ tarifa ≥ base · Σ vsize.
        let mut excluded = HashSet::new();
        for (id, e) in &self.entries {
            let pays = if e.deficit > 0 {
                e.children
                    .iter()
                    .filter_map(|c| self.entries.get(c))
                    .find(|c| c.sponsor_of == Some(*id))
                    .is_some_and(|c| {
                        e.fee.saturating_add(c.fee)
                            >= base_fee.saturating_mul(e.vsize.saturating_add(c.vsize))
                    })
            } else if e.sponsor_of.is_some() {
                true
            } else {
                e.fee >= base_fee.saturating_mul(e.vsize)
            };
            if !pays {
                excluded.insert(*id);
                excluded.extend(self.descendants(id));
            }
        }
        let mut selected: HashSet<Hash48> = HashSet::new();
        let pkg_score = |id: &Hash48, selected: &HashSet<Hash48>| -> (u64, HashSet<Hash48>) {
            let mut pkg: HashSet<Hash48> = self
                .ancestors(id)
                .into_iter()
                .filter(|a| !selected.contains(a))
                .collect();
            pkg.insert(*id);
            let (vs, tip) = pkg
                .iter()
                .filter_map(|x| self.entries.get(x))
                .fold((0u64, 0u64), |a, e| {
                    (a.0.saturating_add(e.vsize), a.1.saturating_add(e.tip))
                });
            (rate(tip, vs), pkg)
        };
        let mut heap: BTreeSet<(u64, Hash48)> = BTreeSet::new();
        let mut score_of: HashMap<Hash48, u64> = HashMap::new();
        // Un padre por debajo de la base nunca va solo: entra como ancestro de su hijo.
        for id in self
            .entries
            .iter()
            .filter(|(i, e)| !excluded.contains(*i) && e.deficit == 0)
            .map(|(i, _)| i)
        {
            let (s, _) = pkg_score(id, &selected);
            heap.insert((s, *id));
            score_of.insert(*id, s);
        }
        let mut out = Vec::new();
        let mut used = 0usize;
        while let Some(&(s, id)) = heap.iter().next_back() {
            heap.remove(&(s, id));
            score_of.remove(&id);
            if selected.contains(&id) {
                continue;
            }
            let (_, pkg) = pkg_score(&id, &selected);
            let size: usize = pkg
                .iter()
                .filter_map(|x| self.entries.get(x))
                .map(|e| e.cost)
                .sum();
            if used + size > max_bytes {
                continue;
            }
            used += size;
            let mut ordered: Vec<&Entry> = pkg.iter().filter_map(|x| self.entries.get(x)).collect();
            ordered.sort_by_key(|e| e.anc.0);
            for e in ordered {
                out.push(e.tx.clone());
            }
            selected.extend(pkg.iter().copied());
            // Los descendientes de lo elegido ya no cargan con esos ancestros.
            let mut touched = HashSet::new();
            for p in &pkg {
                touched.extend(self.descendants(p));
            }
            for d in touched {
                if selected.contains(&d) {
                    continue;
                }
                if let Some(old) = score_of.get(&d).copied() {
                    heap.remove(&(old, d));
                    let (ns, _) = pkg_score(&d, &selected);
                    heap.insert((ns, d));
                    score_of.insert(d, ns);
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
