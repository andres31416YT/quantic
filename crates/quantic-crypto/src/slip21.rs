//! SLIP-0021: derivación jerárquica de llaves secretas, tal cual la define el estándar
//! (<https://github.com/satoshilabs/slips/blob/master/slip-0021.md>).
//!
//! ```text
//! m           = HMAC-SHA512(key = "Symmetric key seed", msg = semilla)
//! hijo(N, e)  = HMAC-SHA512(key = N[0:32], msg = 0x00 ‖ e)
//! Key(N)      = N[32:64]
//! ```
//!
//! La primera mitad de un nodo solo deriva hijos y la segunda solo es llave: filtrar una llave
//! no expone a los hijos de su nodo. Todo es endurecido; no existe derivación pública.
//! Los nodos se guardan en `Zeroizing` y se borran de memoria al soltarse.
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha512;
use zeroize::Zeroizing;

type HmacSha512 = Hmac<Sha512>;

/// Nodo SLIP-0021 (64 bytes secretos).
#[derive(Clone)]
pub struct Node(Zeroizing<[u8; 64]>);

impl zeroize::ZeroizeOnDrop for Node {}

fn hmac_sha512(key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 64]> {
    // HMAC acepta llaves de cualquier largo: `new_from_slice` no falla.
    let mut mac = <HmacSha512 as KeyInit>::new_from_slice(key)
        .unwrap_or_else(|_| unreachable!("HMAC acepta llaves de cualquier largo"));
    for p in parts {
        mac.update(p);
    }
    let mut out = Zeroizing::new([0u8; 64]);
    out.copy_from_slice(&mac.finalize().into_bytes());
    out
}

impl Node {
    /// Nodo raíz `m` desde la semilla maestra (por ejemplo, la semilla BIP-39 de 64 bytes).
    pub fn master(seed: &[u8]) -> Self {
        Self(hmac_sha512(b"Symmetric key seed", &[seed]))
    }
    /// Hijo con la etiqueta `label` (cualquier cadena de bytes).
    pub fn child(&self, label: &[u8]) -> Self {
        Self(hmac_sha512(&self.0[..32], &[&[0u8], label]))
    }
    /// Recorre varias etiquetas en orden.
    pub fn path<L: AsRef<[u8]>>(&self, labels: &[L]) -> Self {
        let mut n = self.clone();
        for l in labels {
            n = n.child(l.as_ref());
        }
        n
    }
    /// `Key(N)`: la llave secreta de 32 bytes del nodo.
    pub fn key(&self) -> &[u8; 32] {
        match self.0.last_chunk::<32>() {
            Some(k) => k,
            None => unreachable!("un nodo mide 64 bytes"),
        }
    }
    /// Los 64 bytes del nodo (solo para vectores de prueba).
    pub fn as_bytes(&self) -> &[u8; 64] {
        &self.0
    }
}

/// Etiqueta de un entero: decimal ASCII, sin ceros a la izquierda (`0` → `"0"`), como exigen
/// SLIP-0021 y SLIP-0027.
pub fn int_label(v: u32) -> String {
    v.to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn h(s: &str) -> Vec<u8> {
        hex::decode(s).unwrap()
    }

    /// Ejemplo del documento SLIP-0021 (semilla BIP-39 de "all all … all", sin contraseña).
    #[test]
    fn ejemplo_de_slip_0021() {
        let s = h(
            "c76c4ac4f4e4a00d6b274d5c39c700bb4a7ddc04fbc6f78e85ca75007b5b495f74a9043eeb77bdd53aa6fc3a0e31462270316fa04b8c19114c8798706cd02ac8",
        );
        let m = Node::master(&s);
        assert_eq!(
            m.key()[..],
            h("dbf12b44133eaab506a740f6565cc117228cbf1dd70635cfa8ddfdc9af734756")[..]
        );
        let s21 = m.child(b"SLIP-0021");
        assert_eq!(
            s21.key()[..],
            h("1d065e3ac1bbe5c7fad32cf2305f7d709dc070d672044a19e610c77cdf33de0d")[..]
        );
        assert_eq!(
            s21.child(b"Master encryption key").key()[..],
            h("ea163130e35bbafdf5ddee97a17b39cef2be4b4f390180d65b54cf05c6a82fde")[..]
        );
        assert_eq!(
            m.path(&["SLIP-0021", "Authentication key"]).key()[..],
            h("47194e938ab24cc82bfa25f6486ed54bebe79c40ae2a5a32ea6db294d81861a6")[..]
        );
    }

    #[test]
    fn enteros_en_decimal_canonico() {
        assert_eq!(int_label(0), "0");
        assert_eq!(int_label(1_364_478_275), "1364478275");
        assert_eq!(int_label(u32::MAX), "4294967295");
        for v in [1u32, 7, 10, 100, 2_147_483_647] {
            let s = int_label(v);
            assert!(!s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn la_llave_no_es_la_mitad_que_deriva() {
        let m = Node::master(&[1u8; 64]);
        assert_eq!(m.key()[..], m.as_bytes()[32..]);
        assert_ne!(m.child(b"a").as_bytes()[..], m.child(b"b").as_bytes()[..]);
    }
}
