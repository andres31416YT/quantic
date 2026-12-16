//! Presincronización de encabezados (anti-DoS, como `HeadersSyncState` de Bitcoin Core).
//!
//! Si la cadena que ofrece un par parte de un punto con menos trabajo que `min_chainwork`, sus
//! encabezados **no se guardan** hasta probar que llega a ese trabajo:
//!
//! 1. **Presincronización**: se validan (encadenamiento, dificultad ASERT, tiempo, PoW,
//!    checkpoints) sin guardarlos. Solo se retiene un compromiso salado de 8 B cada
//!    [`COMMIT_PERIOD`] encabezados. La memoria es O(n / 512).
//! 2. **Redescarga**: alcanzado el trabajo, se piden de nuevo desde el mismo punto. Cada
//!    encabezado tiene que coincidir con los compromisos, y se entregan a la cadena en tandas
//!    de a lo sumo [`COMMIT_PERIOD`], ya verificadas.
//!
//! La sal es secreta y local: el par no puede fabricar una cadena distinta que coincida.
use std::collections::VecDeque;

use quantic_chainstate::{Chain, chain::header_work};
use quantic_consensus::{
    auxpow::check_auxpow,
    pow::{AsertAnchor, meets_target, next_bits, target_from_bits},
    validation::{MAX_FUTURE_SECS, max_future_secs},
};
use quantic_crypto::{
    hash::{sha256d, tagged},
    ids,
};
use quantic_p2p::{MAX_HEADERS, message::HeaderEntry};
use quantic_primitives::{Encodable, Hash48};
use ruint::aliases::U256;

/// Un compromiso cada tantos encabezados (también es el tope del búfer de redescarga).
pub const COMMIT_PERIOD: u64 = 512;
/// Encabezados por segundo transcurrido que puede tener, como mucho, una cadena válida (la
/// regla de la mediana de 11 deja avanzar el reloj 1 s cada 6 bloques).
pub const MAX_HEADERS_PER_SEC: u64 = 6;

/// Qué hacer después de una tanda.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Pedir más desde este localizador.
    More(Vec<Hash48>),
    /// Encabezados verificados para entregar a la cadena; `Some` si hay que pedir más.
    Release(Vec<HeaderEntry>, Option<Vec<Hash48>>),
    /// La cadena del par terminó sin el trabajo mínimo: no se guarda nada (no es una falta).
    LowWork,
    /// Encabezado inválido o que no coincide: el par mintió.
    Invalid(&'static str),
    /// Un encabezado tiene una hora más adelantada que el reloj local de lo que permite
    /// `max_future_secs` (el mismo límite que la validación de la cadena). No es una falta del
    /// par: puede ser nuestro reloj. Se deja y se vuelve a pedir más tarde.
    Future,
}

#[derive(Debug)]
enum Phase {
    Presync,
    Redownload {
        index: u64,
        last: Hash48,
        buffer: Vec<HeaderEntry>,
    },
}

/// Estado de presincronización con un par.
#[derive(Debug)]
pub struct Presync {
    start: Hash48,
    start_work: U256,
    min_work: U256,
    salt: [u8; 32],
    anchor: AsertAnchor,
    last: Hash48,
    last_time: u64,
    height: u64,
    work: U256,
    times: VecDeque<u64>,
    count: u64,
    max_count: u64,
    commitments: Vec<u64>,
    target: u64,
    phase: Phase,
}

fn commit(salt: &[u8; 32], id: &Hash48) -> u64 {
    let h = tagged(quantic_crypto::hash::tags::PRESYNC, &[salt, &id.0]);
    let mut b = [0u8; 8];
    b.copy_from_slice(&h.0[..8]);
    u64::from_le_bytes(b)
}

impl Presync {
    /// Empieza desde `start`, que está en nuestro índice. `None` si no está.
    pub fn new(chain: &Chain, start: &Hash48, now: u64) -> Option<Self> {
        let s = chain.entry(start)?;
        let g = chain.index().ancestor(start, 0)?;
        let mut times = VecDeque::with_capacity(11);
        let mut cur = Some(s);
        while let Some(e) = cur {
            if times.len() == 11 {
                break;
            }
            times.push_front(e.header.time);
            cur = if e.height == 0 {
                None
            } else {
                chain.entry(&e.header.prev_block)
            };
        }
        // Ancla de ASERT de la rama de `start`: génesis y, si ya pasó la transición, sus datos.
        let mut anchor = AsertAnchor::new(g.header.time, g.header.bits);
        let lh = chain.params().asert_launch_height;
        if lh > 0 {
            for height in [lh - 1, lh] {
                if height <= s.height
                    && let Some(e) = chain.index().ancestor(start, height)
                {
                    anchor.observe(chain.params(), e.height, e.header.time, e.header.bits);
                }
            }
        }
        let elapsed = now
            .saturating_add(MAX_FUTURE_SECS)
            .saturating_sub(s.header.time);
        Some(Self {
            start: s.id,
            start_work: s.chainwork,
            min_work: chain.params().min_chainwork,
            salt: quantic_crypto::rng::array::<32>().ok()?,
            anchor,
            last: s.id,
            last_time: s.header.time,
            height: s.height,
            work: U256::ZERO,
            times,
            count: 0,
            max_count: elapsed
                .saturating_mul(MAX_HEADERS_PER_SEC)
                .saturating_add(11),
            commitments: Vec::new(),
            target: 0,
            phase: Phase::Presync,
        })
    }

    /// ¿En redescarga?
    pub fn redownloading(&self) -> bool {
        matches!(self.phase, Phase::Redownload { .. })
    }

    /// Compromisos guardados (para medir memoria).
    pub fn commitments(&self) -> usize {
        self.commitments.len()
    }

    /// Procesa una tanda (respuesta a `getheaders`).
    pub fn process(&mut self, chain: &Chain, batch: &[HeaderEntry], now: u64) -> Step {
        match self.phase {
            Phase::Presync => self.presync(chain, batch, now),
            Phase::Redownload { .. } => self.redownload(batch),
        }
    }

    fn presync(&mut self, chain: &Chain, batch: &[HeaderEntry], now: u64) -> Step {
        let p = chain.params();
        for e in batch {
            let h = &e.header;
            if h.prev_block != self.last {
                return Step::Invalid("encabezado que no encadena");
            }
            let height = self.height + 1;
            let Some(bits) = next_bits(p, &self.anchor, self.height, self.last_time) else {
                return Step::Invalid("dificultad incorrecta");
            };
            if h.bits != bits {
                return Step::Invalid("dificultad incorrecta");
            }
            let mut sorted: Vec<u64> = self.times.iter().copied().collect();
            sorted.sort_unstable();
            let mtp = sorted.get(sorted.len() / 2).copied().unwrap_or(0);
            if h.time <= mtp {
                return Step::Invalid("tiempo inválido");
            }
            if h.time > now.saturating_add(max_future_secs(p, height)) {
                return Step::Future;
            }
            let Some(target) = target_from_bits(h.bits) else {
                return Step::Invalid("bits inválidos");
            };
            let id = ids::block_id(h);
            let pow_ok = match &e.aux_pow {
                Some(a) => check_auxpow(a, &id, p.auxpow_tag, target).is_ok(),
                None => meets_target(&sha256d(&h.to_bytes()), target),
            };
            if !pow_ok {
                return Step::Invalid("prueba de trabajo inválida");
            }
            if chain.checkpoint_at(height).is_some_and(|c| c != id) {
                return Step::Invalid("contradice un checkpoint");
            }
            self.count += 1;
            if self.count > self.max_count {
                return Step::Invalid("más encabezados de los que caben en el tiempo transcurrido");
            }
            self.work = self.work.saturating_add(header_work(h));
            if self.count.is_multiple_of(COMMIT_PERIOD) {
                self.commitments.push(commit(&self.salt, &id));
            }
            if self.times.len() == 11 {
                self.times.pop_front();
            }
            self.times.push_back(h.time);
            self.anchor.observe(p, height, h.time, h.bits);
            self.last = id;
            self.last_time = h.time;
            self.height = height;
        }
        if self.start_work.saturating_add(self.work) >= self.min_work {
            self.target = self.count;
            self.phase = Phase::Redownload {
                index: 0,
                last: self.start,
                buffer: Vec::new(),
            };
            return Step::More(vec![self.start]);
        }
        if batch.len() == MAX_HEADERS {
            Step::More(vec![self.last])
        } else {
            Step::LowWork
        }
    }

    fn redownload(&mut self, batch: &[HeaderEntry]) -> Step {
        let Phase::Redownload {
            index,
            last,
            buffer,
        } = &mut self.phase
        else {
            return Step::Invalid("fase");
        };
        let mut out = Vec::new();
        for e in batch {
            if e.header.prev_block != *last {
                return Step::Invalid("encabezado que no encadena");
            }
            let id = ids::block_id(&e.header);
            *index += 1;
            *last = id;
            if *index > self.target {
                // Más allá de lo presincronizado: ya hay trabajo suficiente, va directo.
                out.append(buffer);
                out.push(e.clone());
                continue;
            }
            buffer.push(e.clone());
            if index.is_multiple_of(COMMIT_PERIOD) {
                let k = (*index / COMMIT_PERIOD - 1) as usize;
                if self.commitments.get(k) != Some(&commit(&self.salt, &id)) {
                    return Step::Invalid("no coincide con la presincronización");
                }
                out.append(buffer);
            }
            if *index == self.target {
                out.append(buffer);
            }
        }
        let done = *index >= self.target;
        let more = if batch.len() == MAX_HEADERS {
            Some(vec![*last])
        } else if done {
            None
        } else {
            // El par cortó antes de lo que mostró: no sigue con la misma cadena.
            return Step::Invalid("la redescarga terminó antes que la presincronización");
        };
        Step::Release(out, more)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;

    use quantic_consensus::ChainParams;
    use quantic_storage::MemoryStore;

    use super::*;

    const T0: u64 = quantic_consensus::genesis::REGTEST_GENESIS_TIME;

    fn chain(min_work: u64) -> Chain {
        let mut p = ChainParams::regtest();
        p.min_chainwork = U256::from(min_work);
        Chain::open(Arc::new(MemoryStore::default()), p).unwrap()
    }

    /// Cadena de `n` encabezados minados sobre el génesis de `c` (sin guardarlos en `c`).
    fn headers(n: u64, salt: u8) -> Vec<HeaderEntry> {
        let mut src = chain(0);
        let mut out = Vec::new();
        for i in 1..=n {
            let b = src.mine_regtest_block(Hash48([salt; 48]), T0 + i).unwrap();
            src.process_block(&b, T0 + i + 10).unwrap();
            out.push(HeaderEntry {
                header: b.header,
                aux_pow: None,
            });
        }
        out
    }

    fn run(c: &Chain, ps: &mut Presync, all: &[HeaderEntry], now: u64) -> (Vec<HeaderEntry>, Step) {
        let mut released = Vec::new();
        let mut pos = 0usize;
        loop {
            let end = (pos + MAX_HEADERS).min(all.len());
            let step = ps.process(c, &all[pos..end], now);
            match step {
                Step::More(ref loc) => {
                    pos = all
                        .iter()
                        .position(|e| ids::block_id(&e.header) == loc[0])
                        .map_or(0, |i| i + 1);
                }
                Step::Release(mut r, more) => {
                    released.append(&mut r);
                    match more {
                        Some(loc) => {
                            pos = all
                                .iter()
                                .position(|e| ids::block_id(&e.header) == loc[0])
                                .map_or(0, |i| i + 1);
                        }
                        None => return (released, Step::Release(Vec::new(), None)),
                    }
                }
                other => return (released, other),
            }
        }
    }

    #[test]
    fn con_trabajo_suficiente_entrega_todo_verificado() {
        let hs = headers(2_100, 1);
        // Trabajo de regtest: 2 por bloque. 4.000 exige ~2.000 encabezados.
        let c = chain(4_000);
        let g = c.tip().unwrap().id;
        let mut ps = Presync::new(&c, &g, T0 + 100_000).unwrap();
        let (released, end) = run(&c, &mut ps, &hs, T0 + 100_000);
        assert_eq!(end, Step::Release(Vec::new(), None));
        assert_eq!(released, hs);
        // Solo se comprometen los 2.000 de la presincronización.
        assert_eq!(ps.commitments(), 2_000 / COMMIT_PERIOD as usize);
    }

    #[test]
    fn sin_trabajo_no_guarda_nada() {
        let hs = headers(300, 1);
        let c = chain(1_000_000);
        let g = c.tip().unwrap().id;
        let mut ps = Presync::new(&c, &g, T0 + 100_000).unwrap();
        assert_eq!(ps.process(&c, &hs, T0 + 100_000), Step::LowWork);
        assert_eq!(c.index().len(), 1);
    }

    #[test]
    fn redescarga_distinta_se_detecta() {
        let hs = headers(1_100, 1);
        let other = headers(1_100, 2);
        let c = chain(2_000);
        let g = c.tip().unwrap().id;
        let mut ps = Presync::new(&c, &g, T0 + 100_000).unwrap();
        assert_eq!(ps.process(&c, &hs, T0 + 100_000), Step::More(vec![g]));
        assert!(ps.redownloading());
        // El par ahora manda otra cadena (que también encadena desde el génesis).
        assert_eq!(
            ps.process(&c, &other, T0 + 100_000),
            Step::Invalid("no coincide con la presincronización")
        );
    }

    #[test]
    fn encabezados_invalidos_o_imposibles() {
        let hs = headers(20, 1);
        let c = chain(1_000_000);
        let g = c.tip().unwrap().id;
        let mut bad = hs.clone();
        bad[5].header.nonce ^= 0xffff_ffff;
        let mut ps = Presync::new(&c, &g, T0 + 100_000).unwrap();
        assert!(matches!(
            ps.process(&c, &bad, T0 + 100_000),
            Step::Invalid(_)
        ));
        // Reloj local apenas después del génesis: 20 encabezados no caben en 1 s.
        let mut ps = Presync::new(&c, &g, T0 - MAX_FUTURE_SECS + 1).unwrap();
        assert!(matches!(
            ps.process(&c, &hs, T0 + 100_000),
            Step::Invalid(_)
        ));
    }

    /// Red de prueba con ajuste de dificultad: el génesis de regtest, ancla propia y fase de
    /// arranque de 20 bloques, para cruzar la transición minando en CPU.
    fn params_con_asert(min_work: U256) -> ChainParams {
        let mut p = ChainParams::regtest();
        p.pow_no_retarget = false;
        p.asert_anchor_bits = Some(0x2000_ffff);
        p.asert_launch_height = 20;
        p.asert_launch_half_life = 3_600;
        p.min_chainwork = min_work;
        p
    }

    /// 60 bloques minados por `chain.rs` (su plantilla lleva los `bits` que calcula), con
    /// intervalos irregulares para que la dificultad se mueva en las dos fases.
    fn cadena_con_asert() -> (Vec<quantic_primitives::Block>, u64) {
        let mut src = Chain::open(
            Arc::new(MemoryStore::default()),
            params_con_asert(U256::ZERO),
        )
        .unwrap();
        let mut t = T0;
        let mut out = Vec::new();
        for i in 0..60u64 {
            t += [20, 300, 60, 200, 5, 400, 120, 90][i as usize % 8];
            let mut b = src
                .block_template(Hash48([3; 48]), Vec::new(), 0, t)
                .unwrap();
            let target = target_from_bits(b.header.bits).unwrap();
            while !meets_target(&sha256d(&b.header.to_bytes()), target) {
                b.header.nonce += 1;
            }
            src.process_block(&b, t + 10).unwrap();
            out.push(b);
        }
        (out, t)
    }

    /// `chain.rs` (que minó y validó la cadena) y `presync.rs` (que la revisa encabezado por
    /// encabezado) calculan la misma dificultad en las dos fases y en la transición, empiecen
    /// desde el génesis, desde antes o desde después de la transición. Un `bits` distinto en la
    /// transición lo rechazan los dos.
    #[test]
    fn presync_y_cadena_dan_la_misma_dificultad() {
        let (blocks, t_fin) = cadena_con_asert();
        let bits: std::collections::BTreeSet<u32> = blocks.iter().map(|b| b.header.bits).collect();
        assert!(bits.len() > 5, "la dificultad tiene que moverse: {bits:x?}");
        let hs: Vec<HeaderEntry> = blocks
            .iter()
            .map(|b| HeaderEntry {
                header: b.header.clone(),
                aux_pow: None,
            })
            .collect();
        let now = t_fin + 1_000;
        // Sin llegar nunca al trabajo mínimo: presync revisa todos y pide más.
        for desde in [0usize, 10, 19, 20, 30] {
            let mut c = Chain::open(
                Arc::new(MemoryStore::default()),
                params_con_asert(U256::MAX >> 1),
            )
            .unwrap();
            for b in &blocks[..desde] {
                c.process_block(b, now).unwrap();
            }
            let start = c.tip().unwrap().id;
            let mut ps = Presync::new(&c, &start, now).unwrap();
            let step = ps.process(&c, &hs[desde..], now);
            // Todos pasaron: pide más o termina por poco trabajo, nunca `Invalid`.
            assert!(
                matches!(step, Step::More(_) | Step::LowWork),
                "desde {desde}: {step:?}"
            );
        }
        // El bloque 21 (primero de la fase normal) con otros bits: lo rechazan presync y la
        // cadena.
        let mut malo = hs[20].header.clone();
        malo.bits = if malo.bits == 0x2000_ffff {
            0x2000_fffe
        } else {
            0x2000_ffff
        };
        let target = target_from_bits(malo.bits).unwrap();
        while !meets_target(&sha256d(&malo.to_bytes()), target) {
            malo.nonce += 1;
        }
        let mut c = Chain::open(
            Arc::new(MemoryStore::default()),
            params_con_asert(U256::MAX >> 1),
        )
        .unwrap();
        for b in &blocks[..20] {
            c.process_block(b, now).unwrap();
        }
        let start = c.tip().unwrap().id;
        let mut ps = Presync::new(&c, &start, now).unwrap();
        let step = ps.process(
            &c,
            &[HeaderEntry {
                header: malo.clone(),
                aux_pow: None,
            }],
            now,
        );
        assert_eq!(step, Step::Invalid("dificultad incorrecta"));
        assert!(c.accept_header(&malo, None, now).is_err());
        assert!(c.accept_header(&hs[20].header, None, now).is_ok());
    }
}
