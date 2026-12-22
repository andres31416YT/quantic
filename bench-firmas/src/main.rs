//! Mide tamaños y tiempos de firma. Uso: `cargo run --release -- [repeticiones] [salida.csv]`.
//! Con `--features doble` mide solo la híbrida, con la verificación doble de ML-DSA.
//!
//! Cada operación se repite muchas veces en un bucle cronometrado. Se toman `repeticiones`
//! muestras, cada una de al menos ~20 ms, y se da la mediana, el cuartil 1 y el 3 del tiempo por
//! operación. Un solo hilo; los mensajes son de 32 B. Cada firma se verifica antes de medir.
use std::{fs::File, hint::black_box, io::Write, time::Instant};

use k256::{
    ecdsa::{
        self,
        signature::hazmat::{PrehashSigner, PrehashVerifier},
    },
    schnorr,
};

const MSG: [u8; 32] = [0x5a; 32];
const CTX: &[u8] = b"bench";

fn aleatorio<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("aleatoriedad del sistema");
    b
}

/// Tiempo por operación, en ns, de `muestras` muestras.
fn mide(muestras: usize, mut f: impl FnMut()) -> Vec<f64> {
    // Calentamiento, y cuántas operaciones caben en ~20 ms.
    let t = Instant::now();
    let mut n = 0u64;
    while t.elapsed().as_millis() < 20 || n < 1 {
        f();
        n += 1;
    }
    (0..muestras)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..n {
                f();
            }
            t.elapsed().as_nanos() as f64 / n as f64
        })
        .collect()
}

fn cuantil(v: &mut [f64], q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    let p = q * (v.len() - 1) as f64;
    let (i, f) = (p.floor() as usize, p.fract());
    v[i] + (v[(i + 1).min(v.len() - 1)] - v[i]) * f
}

struct Fila {
    algoritmo: &'static str,
    nivel: &'static str,
    llave_publica: usize,
    llave_privada: usize,
    firma: usize,
    tiempos: [Vec<f64>; 3],
}

/// Un algoritmo: genera, firma y verifica, con sus tamaños.
trait Esquema {
    const NOMBRE: &'static str;
    const NIVEL: &'static str;
    type Llave;
    fn genera() -> (Self::Llave, Vec<u8>, usize);
    fn firma(k: &Self::Llave) -> Vec<u8>;
    fn verifica(pk: &[u8], sig: &[u8]) -> bool;
}

fn corre<E: Esquema>(muestras: usize) -> Fila {
    let (k, pk, sk_len) = E::genera();
    let sig = E::firma(&k);
    assert!(
        E::verifica(&pk, &sig),
        "{}: la firma no verifica",
        E::NOMBRE
    );
    let mut mala = sig.clone();
    mala[sig.len() / 2] ^= 1;
    assert!(
        !E::verifica(&pk, &mala),
        "{}: acepta una firma alterada",
        E::NOMBRE
    );
    eprintln!("midiendo {}", E::NOMBRE);
    Fila {
        algoritmo: E::NOMBRE,
        nivel: E::NIVEL,
        llave_publica: pk.len(),
        llave_privada: sk_len,
        firma: sig.len(),
        tiempos: [
            mide(muestras, || {
                black_box(E::genera());
            }),
            mide(muestras, || {
                black_box(E::firma(black_box(&k)));
            }),
            mide(muestras, || {
                assert!(E::verifica(black_box(&pk), black_box(&sig)));
            }),
        ],
    }
}

struct Ecdsa;
impl Esquema for Ecdsa {
    const NOMBRE: &'static str = "ECDSA secp256k1";
    const NIVEL: &'static str = "clásico (~128 bits); ninguno frente a Shor";
    type Llave = ecdsa::SigningKey;
    fn genera() -> (Self::Llave, Vec<u8>, usize) {
        let k = ecdsa::SigningKey::from_slice(&aleatorio::<32>()).expect("escalar");
        let pk = k.verifying_key().to_sec1_point(true).as_bytes().to_vec();
        (k, pk, 32)
    }
    fn firma(k: &Self::Llave) -> Vec<u8> {
        // RFC 6979 sobre el resumen ya calculado, como Bitcoin.
        let s: ecdsa::Signature = k.sign_prehash(&MSG).expect("firma");
        s.to_bytes().to_vec()
    }
    fn verifica(pk: &[u8], sig: &[u8]) -> bool {
        let (Ok(vk), Ok(s)) = (
            ecdsa::VerifyingKey::from_sec1_bytes(pk),
            ecdsa::Signature::from_slice(sig),
        ) else {
            return false;
        };
        vk.verify_prehash(&MSG, &s).is_ok()
    }
}

struct Schnorr;
impl Esquema for Schnorr {
    const NOMBRE: &'static str = "Schnorr BIP-340";
    const NIVEL: &'static str = "clásico (~128 bits); ninguno frente a Shor";
    type Llave = schnorr::SigningKey;
    fn genera() -> (Self::Llave, Vec<u8>, usize) {
        let k = schnorr::SigningKey::from_slice(&aleatorio::<32>()).expect("escalar");
        let pk = k.verifying_key().to_bytes().to_vec();
        (k, pk, 32)
    }
    fn firma(k: &Self::Llave) -> Vec<u8> {
        k.sign_raw(&MSG, &aleatorio::<32>())
            .expect("firma")
            .to_bytes()
            .to_vec()
    }
    fn verifica(pk: &[u8], sig: &[u8]) -> bool {
        let (Ok(vk), Ok(s)) = (
            schnorr::VerifyingKey::from_slice(pk),
            schnorr::Signature::from_slice(sig),
        ) else {
            return false;
        };
        vk.verify_raw(&MSG, &s).is_ok()
    }
}

macro_rules! ml_dsa {
    ($t:ident, $p:ty, $nombre:literal, $nivel:literal) => {
        struct $t;
        impl Esquema for $t {
            const NOMBRE: &'static str = $nombre;
            const NIVEL: &'static str = $nivel;
            type Llave = ml_dsa::SigningKey<$p>;
            /// La llave privada se guarda como la semilla de 32 B (FIPS 204 lo permite).
            fn genera() -> (Self::Llave, Vec<u8>, usize) {
                let k = ml_dsa::SigningKey::<$p>::from_seed(&aleatorio::<32>().into());
                let pk = k.expanded_key().verifying_key().encode().to_vec();
                (k, pk, 32)
            }
            /// Firma "hedged", como el nodo.
            fn firma(k: &Self::Llave) -> Vec<u8> {
                let ctx = [0u8, CTX.len() as u8];
                k.expanded_key()
                    .sign_internal(&[&ctx, CTX, &MSG], &aleatorio::<32>().into())
                    .encode()
                    .to_vec()
            }
            fn verifica(pk: &[u8], sig: &[u8]) -> bool {
                let (Ok(pk), Ok(sig)) = (
                    ml_dsa::EncodedVerifyingKey::<$p>::try_from(pk),
                    ml_dsa::EncodedSignature::<$p>::try_from(sig),
                ) else {
                    return false;
                };
                let Some(s) = ml_dsa::Signature::<$p>::decode(&sig) else {
                    return false;
                };
                ml_dsa::VerifyingKey::<$p>::decode(&pk).verify_with_context(&MSG, CTX, &s)
            }
        }
    };
}
ml_dsa!(MlDsa44, ml_dsa::MlDsa44, "ML-DSA-44", "NIST categoría 2");
ml_dsa!(MlDsa65, ml_dsa::MlDsa65, "ML-DSA-65", "NIST categoría 3");
ml_dsa!(MlDsa87, ml_dsa::MlDsa87, "ML-DSA-87", "NIST categoría 5");

macro_rules! slh_dsa {
    ($t:ident, $p:ty, $n:literal, $nombre:literal, $nivel:literal) => {
        struct $t;
        impl Esquema for $t {
            const NOMBRE: &'static str = $nombre;
            const NIVEL: &'static str = $nivel;
            type Llave = slh_dsa::SigningKey<$p>;
            fn genera() -> (Self::Llave, Vec<u8>, usize) {
                use slh_dsa::signature::Keypair;
                let n = $n;
                let s = aleatorio::<96>();
                let k = slh_dsa::SigningKey::<$p>::slh_keygen_internal(
                    &s[..n],
                    &s[n..2 * n],
                    &s[2 * n..3 * n],
                );
                let pk = k.verifying_key().to_vec();
                let sk = k.to_vec().len();
                (k, pk, sk)
            }
            fn firma(k: &Self::Llave) -> Vec<u8> {
                let n = $n;
                let r = aleatorio::<32>();
                k.try_sign_with_context(&MSG, CTX, Some(&r[..n]))
                    .expect("firma")
                    .to_vec()
            }
            fn verifica(pk: &[u8], sig: &[u8]) -> bool {
                let (Ok(vk), Ok(s)) = (
                    slh_dsa::VerifyingKey::<$p>::try_from(pk),
                    slh_dsa::Signature::<$p>::try_from(sig),
                ) else {
                    return false;
                };
                vk.try_verify_with_context(&MSG, CTX, &s).is_ok()
            }
        }
    };
}
slh_dsa!(
    Slh128s,
    slh_dsa::Sha2_128s,
    16,
    "SLH-DSA-SHA2-128s",
    "NIST categoría 1"
);
slh_dsa!(
    Slh128f,
    slh_dsa::Sha2_128f,
    16,
    "SLH-DSA-SHA2-128f",
    "NIST categoría 1"
);
slh_dsa!(
    Slh192s,
    slh_dsa::Sha2_192s,
    24,
    "SLH-DSA-SHA2-192s",
    "NIST categoría 3"
);
slh_dsa!(
    Slh256s,
    slh_dsa::Sha2_256s,
    32,
    "SLH-DSA-SHA2-256s",
    "NIST categoría 5"
);

struct Falcon512;
impl Esquema for Falcon512 {
    const NOMBRE: &'static str = "Falcon-512 (FN-DSA, borrador)";
    const NIVEL: &'static str = "NIST categoría 1";
    type Llave = Vec<u8>;
    fn genera() -> (Self::Llave, Vec<u8>, usize) {
        use fn_dsa::{
            FN_DSA_LOGN_512, KeyPairGenerator, KeyPairGeneratorStandard, sign_key_size,
            vrfy_key_size,
        };
        let mut sk = vec![0u8; sign_key_size(FN_DSA_LOGN_512)];
        let mut pk = vec![0u8; vrfy_key_size(FN_DSA_LOGN_512)];
        KeyPairGeneratorStandard::default().keygen(FN_DSA_LOGN_512, &mut Os, &mut sk, &mut pk);
        let n = sk.len();
        (sk, pk, n)
    }
    /// Se decodifica la llave privada en cada firma: es lo que hace la API.
    fn firma(k: &Self::Llave) -> Vec<u8> {
        use fn_dsa::{DOMAIN_NONE, HASH_ID_RAW, SigningKey, SigningKeyStandard, signature_size};
        let mut sk = SigningKeyStandard::decode(k).expect("llave");
        let mut sig = vec![0u8; signature_size(sk.get_logn())];
        sk.sign(&mut Os, &DOMAIN_NONE, &HASH_ID_RAW, &MSG, &mut sig);
        sig
    }
    fn verifica(pk: &[u8], sig: &[u8]) -> bool {
        use fn_dsa::{DOMAIN_NONE, HASH_ID_RAW, VerifyingKey, VerifyingKeyStandard};
        VerifyingKeyStandard::decode(pk)
            .is_some_and(|vk| vk.verify(sig, &DOMAIN_NONE, &HASH_ID_RAW, &MSG))
    }
}

/// Aleatoriedad del sistema para fn-dsa.
struct Os;
impl fn_dsa::RngCore for Os {
    fn next_u32(&mut self) -> u32 {
        u32::from_le_bytes(aleatorio::<4>())
    }
    fn next_u64(&mut self) -> u64 {
        u64::from_le_bytes(aleatorio::<8>())
    }
    fn fill_bytes(&mut self, dst: &mut [u8]) {
        getrandom::fill(dst).expect("aleatoriedad del sistema");
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), fn_dsa::RngError> {
        self.fill_bytes(dst);
        Ok(())
    }
}
impl fn_dsa::CryptoRng for Os {}

struct Hibrida;
impl Esquema for Hibrida {
    const NOMBRE: &'static str = if cfg!(feature = "doble") {
        "Híbrida Schnorr + ML-DSA-87, verificación doble (la del nodo de producción)"
    } else {
        "Híbrida Schnorr + ML-DSA-87 (la del nodo)"
    };
    const NIVEL: &'static str = "ML-DSA-87 (categoría 5) y además Schnorr (clásico)";
    type Llave = quantic_crypto::hybrid::SecretKey;
    fn genera() -> (Self::Llave, Vec<u8>, usize) {
        use quantic_crypto::{hybrid, mldsa, schnorr};
        let k = hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&aleatorio::<32>()).expect("escalar"),
            mldsa: mldsa::SecretKey::from_seed(&aleatorio::<32>()),
        };
        let p = k.public();
        (k, [&p.schnorr[..], &p.mldsa].concat(), 64)
    }
    fn firma(k: &Self::Llave) -> Vec<u8> {
        let s = k.sign(&MSG).expect("firma");
        [&s.schnorr[..], &s.mldsa].concat()
    }
    fn verifica(pk: &[u8], sig: &[u8]) -> bool {
        use quantic_crypto::hybrid;
        if pk.len() < 32 || sig.len() < 64 {
            return false;
        }
        let pk = hybrid::PublicKey {
            schnorr: pk[..32].try_into().expect("32"),
            mldsa: pk[32..].to_vec(),
        };
        let sig = hybrid::HybridSignature {
            schnorr: sig[..64].try_into().expect("64"),
            mldsa: sig[64..].to_vec(),
        };
        hybrid::verify(&pk, &MSG, &sig).is_ok()
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let muestras: usize = args.get(1).map_or(31, |s| s.parse().expect("repeticiones"));
    let salida = args.get(2).map_or("resultados/firmas.csv", String::as_str);
    let filas = if cfg!(feature = "doble") {
        vec![corre::<Hibrida>(muestras)]
    } else {
        vec![
            corre::<Ecdsa>(muestras),
            corre::<Schnorr>(muestras),
            corre::<MlDsa44>(muestras),
            corre::<MlDsa65>(muestras),
            corre::<MlDsa87>(muestras),
            corre::<Falcon512>(muestras),
            corre::<Slh128s>(muestras),
            corre::<Slh128f>(muestras),
            corre::<Slh192s>(muestras),
            corre::<Slh256s>(muestras),
            corre::<Hibrida>(muestras),
        ]
    };
    let mut f = File::options()
        .append(cfg!(feature = "doble"))
        .write(true)
        .create(true)
        .truncate(!cfg!(feature = "doble"))
        .open(salida)
        .expect("abrir el CSV");
    if !cfg!(feature = "doble") {
        writeln!(
        f,
        "algoritmo,nivel,llave_publica_B,llave_privada_B,firma_B,operacion,muestras,mediana_us,q1_us,q3_us,min_us,max_us"
    )
    .unwrap();
    }
    for x in filas {
        for (op, mut t) in ["generar", "firmar", "verificar"]
            .into_iter()
            .zip(x.tiempos)
        {
            let us = |v: f64| format!("{:.3}", v / 1000.0);
            writeln!(
                f,
                "\"{}\",\"{}\",{},{},{},{},{},{},{},{},{},{}",
                x.algoritmo,
                x.nivel,
                x.llave_publica,
                x.llave_privada,
                x.firma,
                op,
                t.len(),
                us(cuantil(&mut t, 0.5)),
                us(cuantil(&mut t, 0.25)),
                us(cuantil(&mut t, 0.75)),
                us(cuantil(&mut t, 0.0)),
                us(cuantil(&mut t, 1.0)),
            )
            .unwrap();
        }
    }
    eprintln!("escrito {salida}");
}
