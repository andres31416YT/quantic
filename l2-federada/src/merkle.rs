//! Árbol de Merkle de la L2: como C3 (el último nodo impar sube sin duplicarse), con etiquetas
//! propias.
use quantic_crypto::hash::tagged;
use quantic_primitives::Hash48;

use crate::etiquetas::{NODO, VACIO};

/// Raíz de las hojas, en el orden dado. Sin hojas, `tagged(VACIO)`.
pub fn raiz(hojas: &[Hash48]) -> Hash48 {
    if hojas.is_empty() {
        return tagged(VACIO, &[]);
    }
    let mut nivel = hojas.to_vec();
    while nivel.len() > 1 {
        nivel = nivel
            .chunks(2)
            .map(|par| match par {
                [a, b] => tagged(NODO, &[&a.0, &b.0]),
                [a] => *a,
                _ => unreachable!("chunks(2) da uno o dos"),
            })
            .collect();
    }
    nivel[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(n: u8) -> Hash48 {
        Hash48([n; 48])
    }

    #[test]
    fn forma_del_arbol() {
        let n = |a: Hash48, b: Hash48| tagged(NODO, &[&a.0, &b.0]);
        assert_eq!(raiz(&[]), tagged(VACIO, &[]));
        assert_eq!(raiz(&[h(1)]), h(1));
        assert_eq!(raiz(&[h(1), h(2)]), n(h(1), h(2)));
        // El impar sube sin duplicarse.
        assert_eq!(raiz(&[h(1), h(2), h(3)]), n(n(h(1), h(2)), h(3)));
        assert_ne!(raiz(&[h(1), h(2), h(3)]), raiz(&[h(1), h(2), h(3), h(3)]));
        assert_ne!(raiz(&[h(1), h(2)]), raiz(&[h(2), h(1)]), "importa el orden");
    }
}
