//! La frase, cifrada con una contraseña, para guardarla en el navegador.
//!
//! Argon2id (64 MiB, 3 pasadas, 1 hilo: la memoria y las pasadas de la segunda opción recomendada
//! en RFC 9106) y XChaCha20-Poly1305. La sal y el nonce son nuevos en cada cifrado. Los parámetros
//! no se leen del archivo: un archivo alterado no puede debilitarlos. El texto se rellena hasta un
//! largo fijo para no revelar cuánto miden la frase o la contraseña BIP-39.
use anyhow::{anyhow, ensure};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use quantic_crypto::rng;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Mínimo de caracteres de la contraseña.
pub const CONTRASENA_MINIMA: usize = 12;
/// Tope de la contraseña BIP-39, en bytes.
pub const MAX_BIP39: usize = 256;

const KDF: &str = "argon2id-64MiB-3-1";
const MEMORIA_KIB: u32 = 64 * 1024;
const PASADAS: u32 = 3;
const RELLENO: usize = 512;

/// Lo que se guarda: la frase y la contraseña BIP-39 (vacía si no hay).
pub struct Secreto {
    /// 24 palabras.
    pub frase: Zeroizing<String>,
    /// Contraseña BIP-39.
    pub bip39: Zeroizing<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Caja {
    version: u32,
    red: String,
    kdf: String,
    sal: String,
    nonce: String,
    datos: String,
}

/// Llave de cifrado de una contraseña.
fn llave(contrasena: &str, sal: &[u8; 16]) -> anyhow::Result<Zeroizing<[u8; 32]>> {
    let p = Params::new(MEMORIA_KIB, PASADAS, 1, Some(32)).map_err(|e| anyhow!("argon2: {e}"))?;
    let mut k = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, p)
        .hash_password_into(contrasena.as_bytes(), sal, &mut k[..])
        .map_err(|e| anyhow!("argon2: {e}"))?;
    Ok(k)
}

fn cifrador(contrasena: &str, sal: &[u8; 16]) -> anyhow::Result<XChaCha20Poly1305> {
    let k = llave(contrasena, sal)?;
    XChaCha20Poly1305::new_from_slice(&k[..]).map_err(|_| anyhow!("llave inválida"))
}

/// Lo que se autentica sin cifrar.
fn contexto(red: &str) -> String {
    format!("quantic-cartera-web 1 {red} {KDF}")
}

/// Cifra `s` para `red`. Devuelve el texto (JSON) que se guarda.
pub fn cifrar(s: &Secreto, red: &str, contrasena: &str) -> anyhow::Result<String> {
    ensure!(
        contrasena.chars().count() >= CONTRASENA_MINIMA,
        "la contraseña debe tener al menos {CONTRASENA_MINIMA} caracteres"
    );
    ensure!(
        s.bip39.len() <= MAX_BIP39,
        "la contraseña BIP-39 es demasiado larga"
    );
    // Se reserva entero de una vez: al crecer, quedarían copias sin borrar.
    let mut claro = Zeroizing::new(Vec::with_capacity(RELLENO));
    for parte in [s.frase.as_bytes(), b"\n", s.bip39.as_bytes()] {
        claro.extend_from_slice(parte);
    }
    ensure!(
        claro.len() <= RELLENO && !claro.contains(&0),
        "frase o contraseña BIP-39 inválida"
    );
    claro.resize(RELLENO, 0);
    let (sal, nonce) = (rng::array::<16>()?, rng::array::<24>()?);
    let datos = cifrador(contrasena, &sal)?
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &claro,
                aad: contexto(red).as_bytes(),
            },
        )
        .map_err(|_| anyhow!("no se pudo cifrar"))?;
    Ok(serde_json::to_string(&Caja {
        version: 1,
        red: red.into(),
        kdf: KDF.into(),
        sal: hex::encode(sal),
        nonce: hex::encode(nonce),
        datos: hex::encode(datos),
    })?)
}

/// Descifra lo que dio [`cifrar`], que tiene que ser de `red`.
pub fn descifrar(texto: &str, red: &str, contrasena: &str) -> anyhow::Result<Secreto> {
    let c: Caja =
        serde_json::from_str(texto).map_err(|_| anyhow!("la cartera guardada está dañada"))?;
    ensure!(
        c.version == 1 && c.kdf == KDF,
        "la cartera guardada es de otra versión"
    );
    ensure!(
        c.red == red,
        "la cartera guardada es de {}, no de {red}",
        c.red
    );
    let (mut sal, mut nonce) = ([0u8; 16], [0u8; 24]);
    let datos = hex::decode_to_slice(&c.sal, &mut sal)
        .and_then(|()| hex::decode_to_slice(&c.nonce, &mut nonce))
        .and_then(|()| hex::decode(&c.datos))
        .map_err(|_| anyhow!("la cartera guardada está dañada"))?;
    let claro = cifrador(contrasena, &sal)?
        .decrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &datos,
                aad: contexto(red).as_bytes(),
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| anyhow!("contraseña incorrecta, o la cartera guardada está dañada"))?;
    let texto = std::str::from_utf8(&claro)?.trim_end_matches('\0');
    let (frase, bip39) = texto
        .split_once('\n')
        .ok_or_else(|| anyhow!("la cartera guardada está dañada"))?;
    Ok(Secreto {
        frase: Zeroizing::new(frase.into()),
        bip39: Zeroizing::new(bip39.into()),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use argon2::{AssociatedData, ParamsBuilder};

    use super::*;

    const CLAVE: &str = "PRUEBA-NO-USAR";

    fn secreto() -> Secreto {
        Secreto {
            frase: Zeroizing::new("zoo zoo vote".into()),
            bip39: Zeroizing::new("ñandú".into()),
        }
    }

    #[test]
    fn ida_y_vuelta_y_rechazos() {
        let t = cifrar(&secreto(), "regtest", CLAVE).unwrap();
        for x in ["zoo", "vote", "ñandú", CLAVE, &hex::encode("zoo")] {
            assert!(!t.contains(x), "{x} en claro");
        }
        let s = descifrar(&t, "regtest", CLAVE).unwrap();
        assert_eq!(
            (s.frase.as_str(), s.bip39.as_str()),
            ("zoo zoo vote", "ñandú")
        );

        let e = |t: &str, red: &str, c: &str| descifrar(t, red, c).err().unwrap().to_string();
        assert!(e(&t, "regtest", "PRUEBA-NO-USAr").contains("incorrecta"));
        assert!(e(&t, "testnet", CLAVE).contains("es de regtest"));
        // Cambiar la red a mano no sirve: va autenticada.
        assert!(e(&t.replace("regtest", "testnet"), "testnet", CLAVE).contains("incorrecta"));
        assert!(e(&t.replace("64MiB", "1MiB"), "regtest", CLAVE).contains("otra versión"));
        assert!(e("{}", "regtest", CLAVE).contains("dañada"));
    }

    #[test]
    fn cada_cifrado_es_distinto_y_mide_lo_mismo() {
        let a = cifrar(&secreto(), "regtest", CLAVE).unwrap();
        let mut s = secreto();
        s.bip39 = Zeroizing::new(String::new());
        let b = cifrar(&s, "regtest", CLAVE).unwrap();
        let (a, b): (Caja, Caja) = (
            serde_json::from_str(&a).unwrap(),
            serde_json::from_str(&b).unwrap(),
        );
        assert!(a.sal != b.sal && a.nonce != b.nonce && a.datos != b.datos);
        assert_eq!(a.datos.len(), b.datos.len());
        assert!(cifrar(&s, "regtest", "corta").is_err());
    }

    /// Vector oficial de Argon2id, copiado tal cual: RFC 9106, sección 5.3
    /// (<https://www.rfc-editor.org/rfc/rfc9106.txt>, «Argon2id Test Vectors»). 32 KiB, 3 pasadas,
    /// 4 carriles, versión 19, con secreto y datos asociados.
    #[test]
    fn argon2id_vector_del_rfc_9106() {
        let p = ParamsBuilder::new()
            .m_cost(32)
            .t_cost(3)
            .p_cost(4)
            .output_len(32)
            .data(AssociatedData::new(&[0x04; 12]).unwrap())
            .build()
            .unwrap();
        let mut tag = [0u8; 32];
        Argon2::new_with_secret(&[0x03; 8], Algorithm::Argon2id, Version::V0x13, p)
            .unwrap()
            .hash_password_into(&[0x01; 32], &[0x02; 16], &mut tag)
            .unwrap();
        let rfc = "0d 64 0d f5 8d 78 76 6c 08 c0 37 a3 4a 8b 53 c9 d0 \
                   1e f0 45 2d 75 b6 5e b5 25 20 e9 6b 01 e6 59";
        assert_eq!(hex::encode(tag), rfc.replace(' ', ""));
    }

    /// Con los parámetros de la cartera, que no son los del RFC. Calculado con otra
    /// implementación, la de referencia en C: argon2-cffi 25.1.0 (argon2-cffi-bindings 26.2.0):
    ///
    /// ```text
    /// python3 -c 'from argon2.low_level import hash_secret_raw, Type
    /// print(hash_secret_raw(b"PRUEBA-NO-USAR", b"sal-de-prueba-16", time_cost=3,
    ///     memory_cost=65536, parallelism=1, hash_len=32, type=Type.ID).hex())'
    /// ```
    #[test]
    fn llave_de_la_contrasena_coincide_con_argon2_cffi() {
        let k = llave(CLAVE, b"sal-de-prueba-16").unwrap();
        assert_eq!(
            hex::encode(&k[..]),
            "ba9b747bab71093ed7ccb8ed7066737e2586fa9556a0f858d04ed38cb4aa0326"
        );
    }
}
