//! Commit-reveal latente (Dryja, 2025). Inactivo al lanzamiento; se enciende con la
//! válvula de emergencia si aparece una computadora cuántica capaz de romper llaves
//! **durante** la ventana entre que una transacción se publica y se mina.
//!
//! Con la válvula activa, gastar la hoja A exige que antes exista, con al menos
//! `reveal_delay` bloques de profundidad, una salida de valor 0 cuyo `commitment` sea
//! `C = H("Quantic/commit" ‖ txid_reveal ‖ hash_hoja)`. Quien vea las llaves en el mempool
//! ya no puede adelantarse: su transacción no tendría un commit previo.
use quantic_crypto::hash::{tagged, tags};
use quantic_primitives::Hash48;

/// Índice de commits confirmados (lo implementa `quantic-chainstate`).
pub trait CommitIndex {
    /// Altura a la que se confirmó el commit, si existe.
    fn commit_height(&self, c: &Hash48) -> Option<u64>;
}

/// Calcula el compromiso.
pub fn commitment(reveal_txid: &Hash48, leaf_hash: &Hash48) -> Hash48 {
    tagged(tags::COMMIT, &[&reveal_txid.0, &leaf_hash.0])
}

/// Comprueba la regla para una entrada.
pub fn check(
    idx: &(impl CommitIndex + ?Sized),
    reveal_txid: &Hash48,
    leaf_hash: &Hash48,
    height: u64,
    delay: u64,
) -> bool {
    idx.commit_height(&commitment(reveal_txid, leaf_hash))
        .is_some_and(|h| height >= h.saturating_add(delay))
}
