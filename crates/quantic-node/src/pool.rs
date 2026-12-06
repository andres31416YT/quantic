//! Mempool al día con la cadena.
//!
//! * Bloque conectado: salen sus transacciones y las que gastan lo mismo que ellas.
//! * Bloque deshecho (reorganización): sus transacciones (menos la coinbase) vuelven a la
//!   mempool, revalidadas contra el estado y la tarifa base **nuevos**, después de aplicar todos
//!   los cambios. Las que la rama nueva ya minó o contradice no entran.
//! * Si la cadena perdió eventos por desborde (descarga inicial larga), la mempool se vacía:
//!   es más seguro que quedar con transacciones que ya no valen.
use quantic_chainstate::{Chain, ChainEvent};
use quantic_mempool::Mempool;
use quantic_primitives::Transaction;
use tracing::debug;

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
                if let Ok(Some(b)) = chain.block(&id) {
                    mp.remove_for_block(&b);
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
    let base = chain.next_block_base_fee().unwrap_or(1);
    let mut n = 0;
    // Se deshicieron de la punta hacia atrás: se devuelven del más viejo al más nuevo, para que
    // un padre entre antes que su hijo.
    for txs in returned.into_iter().rev() {
        for tx in txs {
            if mp.accept(tx, chain.state(), base).is_ok() {
                n += 1;
            }
        }
    }
    n
}
