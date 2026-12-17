//! Mempool al día con la cadena.
//!
//! * Bloque conectado: salen sus transacciones (y se anotan en el estimador de tarifas) y las
//!   que gastan lo mismo que ellas, con sus descendientes.
//! * Bloque deshecho (reorganización): sus transacciones (menos la coinbase) vuelven a la
//!   mempool, revalidadas contra el estado y la tarifa base **nuevos**, después de aplicar todos
//!   los cambios. Las que la rama nueva ya minó o contradice no entran. Después se sacan las
//!   que dejaron de valer (entradas que desaparecieron, coinbase que dejó de estar madura).
//! * Si la cadena perdió eventos por desborde (descarga inicial larga), la mempool se vacía:
//!   es más seguro que quedar con transacciones que ya no valen.
use quantic_chainstate::{Chain, ChainEvent};
use quantic_consensus::timelock::MtpLookup;
use quantic_mempool::{AcceptCtx, Mempool, MempoolError};
use quantic_primitives::Transaction;
use tracing::debug;

/// Datos para validar una tx que entraría en el próximo bloque.
pub fn accept_ctx(chain: &Chain) -> AcceptCtx<'_> {
    let tip = chain.tip();
    AcceptCtx {
        base_fee: chain
            .next_block_base_fee()
            .unwrap_or(quantic_consensus::fees::MIN_BASE_FEE),
        next_height: tip.map_or(0, |t| t.height + 1),
        coinbase_maturity: chain.params().coinbase_maturity,
        tip: tip.map_or(quantic_primitives::Hash48::ZERO, |t| t.id),
        median_time_past: tip
            .and_then(|t| chain.index().median_time_past(&t.id, t.height))
            .unwrap_or(0),
        mtp: Some(chain.index()),
    }
}

/// Aplica a la mempool los cambios de la cadena desde la última llamada. Devuelve cuántas
/// transacciones volvieron de bloques deshechos.
pub fn update_mempool(chain: &mut Chain, mp: &mut Mempool) -> usize {
    let (events, overflow) = chain.take_events();
    if overflow {
        debug!("eventos de la cadena perdidos; se vacía la mempool");
        mp.clear();
    }
    let mut returned: Vec<Vec<Transaction>> = Vec::new();
    for ev in events {
        match ev {
            ChainEvent::Connected(id) => {
                let h = chain.index().get(&id).map(|e| e.height);
                if let (Ok(Some(b)), Some(h)) = (chain.block(&id), h) {
                    mp.remove_for_block(&b, h);
                }
            }
            ChainEvent::Disconnected(id) => {
                if let Ok(Some(b)) = chain.block(&id) {
                    returned.push(b.txs.into_iter().skip(1).collect());
                }
            }
        }
    }
    if returned.is_empty() {
        return 0;
    }
    // Se deshicieron de la punta hacia atrás: se devuelven del más viejo al más nuevo, para que
    // un padre entre antes que su hijo.
    let n = reaccept(chain, mp, returned.into_iter().rev().flatten()).len();
    // Al final: un hijo cuyo padre volvió ya lo tiene en la mempool.
    mp.revalidate(chain.state(), &accept_ctx(chain));
    n
}

/// Vuelve a pasar `txs` (cada padre antes que sus hijos) por la validación completa de la
/// mempool contra el estado **actual** de la cadena: firmas, UTXO, bloqueos por tiempo, madurez,
/// tarifa y límites. Lo que no pasa se descarta. Un padre que no llega a la base o a la propina
/// mínima solo entra como paquete con su hijo (`accept_package`, con sus propias reglas).
/// Devuelve los txid aceptados. Se usa al deshacer bloques y al recargar `mempool.dat`.
pub fn reaccept(
    chain: &Chain,
    mp: &mut Mempool,
    txs: impl IntoIterator<Item = Transaction>,
) -> Vec<quantic_primitives::Hash48> {
    let ctx = accept_ctx(chain);
    let mut ok = Vec::new();
    let mut held: std::collections::HashMap<quantic_primitives::Hash48, Transaction> =
        std::collections::HashMap::new();
    for tx in txs {
        match mp.accept(tx.clone(), chain.state(), &ctx) {
            Ok(id) => ok.push(id),
            Err(MempoolError::LowFee | MempoolError::LowTip) => {
                held.insert(quantic_crypto::ids::txid(&tx), tx);
            }
            Err(MempoolError::MissingInput) => {
                let Some(pid) = tx
                    .inputs
                    .iter()
                    .map(|i| i.prevout.txid)
                    .find(|t| held.contains_key(t))
                else {
                    continue;
                };
                if let Some(parent) = held.remove(&pid)
                    && let Ok((p, c)) = mp.accept_package(parent, tx, chain.state(), &ctx)
                {
                    ok.extend([p, c]);
                }
            }
            Err(_) => {}
        }
    }
    ok
}
