//! Minería fusionada por RPC (M0-8): `getauxblock` / `submitauxblock`.
//!
//! 1. [`AuxTemplates::create`] arma el próximo bloque con la mempool (sin pasar de la zona sin
//!    penalización del tamaño) y devuelve su id y el **compromiso** que el pool pone una sola
//!    vez en la coinbase de Bitcoin: `etiqueta ‖ id` (56 bytes en mainnet: `QNTCBLK:` + 48).
//! 2. El pool mina Bitcoin como siempre. Cada encabezado de Bitcoin con
//!    SHA-256d ≤ objetivo **de Quantic** sirve, aunque no alcance el de Bitcoin.
//! 3. [`AuxTemplates::submit`] recibe la prueba (coinbase de Bitcoin, rama Merkle, encabezado de
//!    80 B), la valida y entrega el bloque a la cadena, que lo valida entero como a cualquier
//!    otro.
//!
//! Las plantillas viven en memoria: como mucho [`MAX_TEMPLATES`], y las que ya no salen de la
//! punta se descartan.
use std::collections::{HashMap, VecDeque};

use quantic_chainstate::Chain;
use quantic_consensus::{auxpow::check_auxpow, pow::target_from_bits};
use quantic_crypto::ids;
use quantic_mempool::Mempool;
use quantic_primitives::{AuxPow, Block, Hash48};

/// Plantillas guardadas a la vez.
pub const MAX_TEMPLATES: usize = 64;
/// Margen bajo la zona sin penalización para el encabezado y la coinbase.
const HEADROOM: u64 = 64 * 1024;

/// Trabajo para un pool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuxWork {
    /// Id del bloque de Quantic (lo que se compromete).
    pub id: Hash48,
    /// Bloque anterior.
    pub prev: Hash48,
    /// Altura del bloque.
    pub height: u64,
    /// `bits` del bloque.
    pub bits: u32,
    /// Objetivo de Quantic, big-endian (comparar con SHA-256d del encabezado de Bitcoin leído
    /// como número little-endian, igual que en Bitcoin).
    pub target: [u8; 32],
    /// Valor de la coinbase de Quantic (subsidio + propinas), en quanta.
    pub coinbase_value: u64,
    /// Bytes exactos a poner **una sola vez** en la coinbase de Bitcoin: etiqueta ‖ id.
    pub commitment: Vec<u8>,
    /// Transacciones del bloque, contando la coinbase.
    pub tx_count: usize,
}

/// Plantillas entregadas y todavía no usadas.
#[derive(Debug, Default)]
pub struct AuxTemplates {
    by_id: HashMap<Hash48, Block>,
    order: VecDeque<Hash48>,
}

impl AuxTemplates {
    /// Plantillas guardadas.
    pub fn len(&self) -> usize {
        self.by_id.len()
    }

    /// ¿No hay ninguna?
    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Arma una plantilla sobre la punta que paga a `to`.
    pub fn create(
        &mut self,
        chain: &Chain,
        mp: &Mempool,
        to: Hash48,
        now: u64,
    ) -> Result<AuxWork, String> {
        let tip = chain
            .tip()
            .ok_or("la red no tiene génesis todavía")?
            .clone();
        // Las de otra punta ya no sirven.
        self.by_id.retain(|_, b| b.header.prev_block == tip.id);
        self.order.retain(|id| self.by_id.contains_key(id));

        let base = chain
            .next_block_base_fee()
            .unwrap_or(quantic_consensus::fees::MIN_BASE_FEE);
        let free = chain.next_block_size_limits().map_or(0, |l| l.1);
        let room = usize::try_from(free.saturating_sub(HEADROOM)).unwrap_or(0);
        let txs = mp.select(room, base);
        let tips = txs
            .iter()
            .filter_map(|t| mp.get(&ids::txid(t)))
            .map(|e| e.fee.saturating_sub(base.saturating_mul(e.vsize)))
            .fold(0u64, u64::saturating_add);
        let b = chain
            .block_template(to, txs, tips, now)
            .map_err(|e| e.to_string())?;
        let id = ids::block_id(&b.header);
        let target = target_from_bits(b.header.bits).ok_or("bits inválidos")?;
        let work = AuxWork {
            id,
            prev: tip.id,
            height: tip.height + 1,
            bits: b.header.bits,
            target: target.to_be_bytes::<32>(),
            coinbase_value: b.txs[0].outputs.iter().map(|o| o.value.0).sum(),
            commitment: [chain.params().auxpow_tag, &id.0[..]].concat(),
            tx_count: b.txs.len(),
        };
        if self.by_id.insert(id, b).is_none() {
            self.order.push_back(id);
        }
        while self.order.len() > MAX_TEMPLATES {
            if let Some(old) = self.order.pop_front() {
                self.by_id.remove(&old);
            }
        }
        Ok(work)
    }

    /// Entrega la prueba de la plantilla `id`. Devuelve el id del bloque aceptado.
    pub fn submit(
        &mut self,
        chain: &mut Chain,
        id: &Hash48,
        aux: AuxPow,
        now: u64,
    ) -> Result<Hash48, String> {
        let b = self
            .by_id
            .get(id)
            .ok_or("plantilla desconocida o vencida: pida otra con getauxblock")?;
        if chain.tip().map(|t| t.id) != Some(b.header.prev_block) {
            return Err("plantilla obsoleta: la punta cambió; pida otra con getauxblock".into());
        }
        let target = target_from_bits(b.header.bits).ok_or("bits inválidos")?;
        check_auxpow(&aux, id, chain.params().auxpow_tag, target).map_err(|e| e.to_string())?;
        let mut b = b.clone();
        b.aux_pow = Some(aux);
        chain.process_block(&b, now).map_err(|e| e.to_string())?;
        self.by_id.remove(id);
        self.order.retain(|x| x != id);
        Ok(*id)
    }
}
