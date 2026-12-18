//! Cartera vigilada (solo vigilancia): los compromisos que el nodo sigue, con sus datos (que
//! arma el nodo: etiqueta, ruta…) y sus salidas y gastos, en la columna `wallet`.
//!
//! Claves:
//! - `a` ‖ compromiso (48) → datos del nodo (opacos para la cadena);
//! - `e` ‖ clave de `addrindex` (compromiso ‖ altura ‖ posición ‖ tipo ‖ n) → mismo valor que en
//!   `addrindex`, solo para los compromisos vigilados.
//!
//! Los eventos `e` se escriben y se borran en el mismo lote atómico que el resto del bloque
//! (`apply_block`/`undo_block`): una reorganización los deshace como al UTXO. Los datos `a` no
//! dependen de la cadena y el nodo los cambia directamente. Nunca hay llaves: solo compromisos.
use std::collections::{HashMap, HashSet};

use quantic_primitives::{Block, Hash48, OutPoint, TxOut};
use quantic_storage::{Column, Op};

use crate::indices::{AddrEvent, addr_entries, decode_addr};

/// Prefijo de los datos de una dirección vigilada.
pub(crate) const META: u8 = b'a';
/// Prefijo de los eventos.
pub(crate) const EVENT: u8 = b'e';
/// Tope de tx de la cartera pendientes de avisar (`txnotify`); si nadie las retira, se
/// descartan las más viejas.
pub const MAX_PENDIENTES: usize = 10_000;

/// Clave de los datos de `c`.
pub(crate) fn meta_key(c: &Hash48) -> Vec<u8> {
    [&[META][..], &c.0].concat()
}

/// Prefijo de los eventos de `c`.
pub(crate) fn event_prefix(c: &Hash48) -> Vec<u8> {
    [&[EVENT][..], &c.0].concat()
}

/// Lee un evento (clave con prefijo).
pub(crate) fn decode_event(k: &[u8], v: &[u8]) -> Option<AddrEvent> {
    match k.split_first() {
        Some((&EVENT, rest)) => decode_addr(rest, v),
        _ => None,
    }
}

/// Eventos de la cartera del bloque `b` en `height`, solo de `watch`: (compromiso, clave,
/// valor).
pub(crate) fn entries(
    b: &Block,
    height: u64,
    spent: &HashMap<OutPoint, TxOut>,
    watch: &HashSet<Hash48>,
) -> Vec<(Hash48, Vec<u8>, Vec<u8>)> {
    addr_entries(b, height, spent, Some(watch))
        .into_iter()
        .map(|(c, k, v)| (c, [&[EVENT][..], &k].concat(), v))
        .collect()
}

/// Escrituras (o borrados, si `undo`) de los eventos de la cartera de un bloque.
pub(crate) fn block_ops(entries: Vec<(Hash48, Vec<u8>, Vec<u8>)>, undo: bool) -> Vec<Op> {
    entries
        .into_iter()
        .map(|(_, k, v)| {
            if undo {
                Op::Delete(Column::Wallet, k)
            } else {
                Op::Put(Column::Wallet, k, v)
            }
        })
        .collect()
}

/// Tx de la cartera recién confirmada (para `txnotify`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalletTx {
    /// txid.
    pub txid: Hash48,
    /// Bloque que la confirmó.
    pub block: Hash48,
    /// Altura del bloque.
    pub height: u64,
}
