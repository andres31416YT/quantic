//! Prueba diferencial de ML-DSA-87: RustCrypto y libcrux tienen que dar el mismo veredicto
//! para cualquier firma. Parte de una firma válida y la altera con los bytes de entrada, para
//! llegar a las ramas profundas de la verificación (normas, pistas, reconstrucción de w1).
#![no_main]
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use quantic_crypto::mldsa;

struct Base {
    pk: Vec<u8>,
    sig: Vec<u8>,
}

fn base() -> &'static Base {
    static B: OnceLock<Base> = OnceLock::new();
    B.get_or_init(|| {
        let sk = mldsa::SecretKey::from_seed(&[0x51; 32]);
        let sig = sk.sign(b"quantic", b"QTC-HYB-v1").unwrap_or_default();
        Base { pk: sk.public(), sig }
    })
}

fuzz_target!(|data: &[u8]| {
    let b = base();
    let mut sig = b.sig.clone();
    let mut pk = b.pk.clone();
    // Cada 3 bytes de entrada: posición (2 B) y máscara (1 B). El bit alto de la posición
    // elige si se altera la firma o la llave.
    for c in data.chunks_exact(3) {
        let pos = usize::from(u16::from_le_bytes([c[0], c[1]]));
        let target = if pos & 0x8000 == 0 { &mut sig } else { &mut pk };
        let len = target.len();
        if let Some(x) = target.get_mut((pos & 0x7fff) % len) {
            *x ^= c[2];
        }
    }
    let (a, b2) = mldsa::verify_each(&pk, b"quantic", b"QTC-HYB-v1", &sig);
    assert_eq!(a, b2, "RustCrypto {a}, libcrux {b2}");
});
