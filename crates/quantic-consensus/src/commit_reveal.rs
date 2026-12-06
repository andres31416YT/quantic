//! Commit-reveal latente (Dryja, 2025). Inactivo al lanzamiento; se enciende con la
//! válvula de emergencia si aparece una computadora cuántica capaz de romper llaves
//! **durante** la ventana entre que una transacción se publica y se mina.
//!
//! Un commit es una salida de valor 0 con dos campos (ver `quantic_primitives::TxOut`):
//!
//! * `clave = H("Quantic/commit-key" ‖ hash_hoja)`: identifica la hoja sin revelarla;
//! * `C = H("Quantic/commit" ‖ txid_reveal ‖ hash_hoja)`: ata el commit a una transacción.
//!
//! Con la válvula activa, gastar la hoja A exige que el commit **más antiguo** pendiente de su
//! clave (altura, y posición en el bloque como desempate) sea `C` y tenga al menos
//! `reveal_delay` bloques de profundidad. Quien vea las llaves en el mempool y haga su propio
//! commit llega tarde para siempre: el del dueño es más antiguo, aunque el dueño tarde en minar.
//! Cada gasto consume el commit que usó.
//!
//! No protege una hoja que ya se reveló antes (dirección reutilizada): un atacante puede hacer
//! su commit antes que el próximo del dueño. Ver `docs/threat-model.md`.
use quantic_crypto::hash::{tagged, tags};
use quantic_primitives::Hash48;

/// Commits pendientes que se guardan por clave; los que llegan después se ignoran (nunca
/// serían el más antiguo antes de que se consuman los 8 anteriores). Acota el índice frente a
/// quien llene de commits una hoja ya conocida.
pub const MAX_COMMITS_PER_KEY: usize = 8;

/// Commit confirmado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitRecord {
    /// Altura del bloque.
    pub height: u64,
    /// Posición de la transacción en el bloque.
    pub tx_index: u32,
    /// Índice de la salida.
    pub vout: u32,
    /// `C`.
    pub c: Hash48,
}

/// Índice de commits confirmados (lo implementa `quantic-chainstate`).
pub trait CommitIndex {
    /// El commit pendiente más antiguo de esa clave.
    fn oldest_commit(&self, key: &Hash48) -> Option<CommitRecord>;
}

/// Clave de la hoja.
pub fn commit_key(leaf_hash: &Hash48) -> Hash48 {
    tagged(tags::COMMIT_KEY, &[&leaf_hash.0])
}

/// Calcula `C`.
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
    idx.oldest_commit(&commit_key(leaf_hash)).is_some_and(|r| {
        r.c == commitment(reveal_txid, leaf_hash) && height >= r.height.saturating_add(delay)
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct Idx(HashMap<Hash48, Vec<CommitRecord>>);
    impl CommitIndex for Idx {
        fn oldest_commit(&self, key: &Hash48) -> Option<CommitRecord> {
            self.0.get(key).and_then(|v| v.first().copied())
        }
    }

    fn rec(height: u64, c: Hash48) -> CommitRecord {
        CommitRecord {
            height,
            tx_index: 1,
            vout: 0,
            c,
        }
    }

    #[test]
    fn gana_el_commit_mas_antiguo() {
        let leaf = Hash48([7; 48]);
        let honest = Hash48([1; 48]);
        let thief = Hash48([2; 48]);
        let mut idx = Idx::default();
        idx.0.insert(
            commit_key(&leaf),
            vec![
                rec(100, commitment(&honest, &leaf)),
                rec(101, commitment(&thief, &leaf)),
            ],
        );
        // Mucho después: los dos tienen profundidad de sobra, solo vale el más antiguo.
        assert!(check(&idx, &honest, &leaf, 10_000, 21));
        assert!(!check(&idx, &thief, &leaf, 10_000, 21));
        // Y el más antiguo tampoco vale antes de su espera.
        assert!(!check(&idx, &honest, &leaf, 120, 21));
        assert!(check(&idx, &honest, &leaf, 121, 21));
    }

    #[test]
    fn la_clave_no_revela_la_hoja_ni_coincide_con_c() {
        let leaf = Hash48([7; 48]);
        assert_ne!(commit_key(&leaf), leaf);
        assert_ne!(commit_key(&leaf), commitment(&Hash48::ZERO, &leaf));
    }
}
