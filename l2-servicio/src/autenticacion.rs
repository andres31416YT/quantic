//! Autenticación de los mensajes entre el coordinador y los miembros de la federación.
//!
//! Cada miembro comparte con el coordinador una clave (archivo privado 0600). Una petición lleva
//! la cabecera `x-quantic-autenticacion: <segundos>:<hmac>`, con HMAC-SHA256 sobre el método, la
//! ruta, la hora y el cuerpo; el miembro la rechaza si la hora se aleja más de
//! [`VENTANA_S`] de la suya. La respuesta lleva la misma cabecera con un HMAC sobre el de la
//! petición, el código y el cuerpo: así el coordinador sabe que respondió ese miembro a esa
//! petición. Repetir una petición dentro de la ventana no sirve de nada: firmar y recibir una
//! publicación dan lo mismo la segunda vez.
//!
//! Esto es una defensa más: un miembro no firma nada sin verificarlo por su cuenta, y el
//! coordinador comprueba cada firma con la llave pública del miembro.

use hmac::{KeyInit, Mac};
use sha2::Sha256;

/// Cabecera con la autenticación.
pub const CABECERA: &str = "x-quantic-autenticacion";
/// Diferencia de hora aceptada, en segundos.
pub const VENTANA_S: u64 = 60;
/// Largo mínimo de una clave, en bytes.
pub const MIN_CLAVE: usize = 16;

type H = hmac::Hmac<Sha256>;

fn mac(clave: &[u8], partes: &[&[u8]]) -> H {
    // HMAC acepta claves de cualquier largo: `new_from_slice` no falla.
    let Ok(mut m) = <H as KeyInit>::new_from_slice(clave) else {
        unreachable!("HMAC acepta claves de cualquier largo")
    };
    for p in partes {
        m.update(&(p.len() as u64).to_le_bytes());
        m.update(p);
    }
    m
}

fn pedido_mac(clave: &[u8], metodo: &str, ruta: &str, hora: u64, cuerpo: &[u8]) -> H {
    mac(
        clave,
        &[
            b"QTC-L2-PEDIDO-v1",
            metodo.as_bytes(),
            ruta.as_bytes(),
            &hora.to_le_bytes(),
            cuerpo,
        ],
    )
}

/// La cabecera de una petición.
pub fn pedido(clave: &[u8], metodo: &str, ruta: &str, hora: u64, cuerpo: &[u8]) -> String {
    let m = pedido_mac(clave, metodo, ruta, hora, cuerpo)
        .finalize()
        .into_bytes();
    format!("{hora}:{}", hex::encode(m))
}

/// Comprueba la cabecera de una petición. Devuelve su HMAC, para autenticar la respuesta.
pub fn comprobar_pedido(
    clave: &[u8],
    metodo: &str,
    ruta: &str,
    cuerpo: &[u8],
    cabecera: Option<&str>,
    ahora: u64,
) -> Result<Vec<u8>, &'static str> {
    let c = cabecera.ok_or("falta la autenticación")?;
    let (h, m) = c.split_once(':').ok_or("autenticación mal formada")?;
    let hora: u64 = h.parse().map_err(|_| "autenticación mal formada")?;
    if hora.abs_diff(ahora) > VENTANA_S {
        return Err("autenticación fuera de hora");
    }
    let m = hex::decode(m).map_err(|_| "autenticación mal formada")?;
    pedido_mac(clave, metodo, ruta, hora, cuerpo)
        .verify_slice(&m)
        .map_err(|_| "autenticación inválida")?;
    Ok(m)
}

/// La cabecera de la respuesta a la petición con HMAC `de_pedido`.
pub fn respuesta(clave: &[u8], de_pedido: &[u8], codigo: u16, cuerpo: &[u8]) -> String {
    let m = mac(
        clave,
        &[
            b"QTC-L2-RESPUESTA-v1",
            de_pedido,
            &codigo.to_le_bytes(),
            cuerpo,
        ],
    );
    hex::encode(m.finalize().into_bytes())
}

/// Comprueba la cabecera de una respuesta.
pub fn comprobar_respuesta(
    clave: &[u8],
    de_pedido: &[u8],
    codigo: u16,
    cuerpo: &[u8],
    cabecera: Option<&str>,
) -> Result<(), &'static str> {
    let m = hex::decode(cabecera.ok_or("respuesta sin autenticación")?)
        .map_err(|_| "respuesta con autenticación mal formada")?;
    mac(
        clave,
        &[
            b"QTC-L2-RESPUESTA-v1",
            de_pedido,
            &codigo.to_le_bytes(),
            cuerpo,
        ],
    )
    .verify_slice(&m)
    .map_err(|_| "respuesta con autenticación inválida")
}

/// El HMAC de una cabecera de petición (lo que va después de `:`).
pub fn mac_de(cabecera: &str) -> Option<Vec<u8>> {
    hex::decode(cabecera.split_once(':')?.1).ok()
}

/// Lee una clave de un archivo privado (0600 en Unix): hexadecimal, al menos [`MIN_CLAVE`] bytes.
pub fn leer_clave(ruta: &std::path::Path) -> anyhow::Result<Vec<u8>> {
    let t = quantic_cli::secreto::leer_archivo_privado(ruta)?;
    let c = hex::decode(t.trim())
        .map_err(|_| anyhow::anyhow!("{}: la clave va en hexadecimal", ruta.display()))?;
    anyhow::ensure!(
        c.len() >= MIN_CLAVE,
        "{}: la clave tiene que tener al menos {MIN_CLAVE} bytes",
        ruta.display()
    );
    Ok(c)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn pedido_y_respuesta() {
        let k = [7u8; 32];
        let c = pedido(&k, "POST", "/firmar", 1000, b"cuerpo");
        let m = comprobar_pedido(&k, "POST", "/firmar", b"cuerpo", Some(&c), 1030).unwrap();
        assert_eq!(Some(m.clone()), mac_de(&c));
        // Otra clave, otro cuerpo, otra ruta, otro método, fuera de hora o sin cabecera: no.
        for (clave, metodo, ruta, cuerpo, ahora) in [
            ([8u8; 32], "POST", "/firmar", &b"cuerpo"[..], 1000),
            (k, "POST", "/firmar", &b"cuerpO"[..], 1000),
            (k, "POST", "/publicado", &b"cuerpo"[..], 1000),
            (k, "GET", "/firmar", &b"cuerpo"[..], 1000),
            (k, "POST", "/firmar", &b"cuerpo"[..], 1061),
            (k, "POST", "/firmar", &b"cuerpo"[..], 939),
        ] {
            assert!(comprobar_pedido(&clave, metodo, ruta, cuerpo, Some(&c), ahora).is_err());
        }
        assert!(comprobar_pedido(&k, "POST", "/firmar", b"cuerpo", None, 1000).is_err());
        assert!(comprobar_pedido(&k, "POST", "/firmar", b"cuerpo", Some("1000:zz"), 1000).is_err());
        let r = respuesta(&k, &m, 200, b"ok");
        comprobar_respuesta(&k, &m, 200, b"ok", Some(&r)).unwrap();
        assert!(comprobar_respuesta(&k, &m, 409, b"ok", Some(&r)).is_err());
        assert!(comprobar_respuesta(&k, &m, 200, b"oK", Some(&r)).is_err());
        assert!(comprobar_respuesta(&k, &[0; 32], 200, b"ok", Some(&r)).is_err());
        assert!(comprobar_respuesta(&[1; 32], &m, 200, b"ok", Some(&r)).is_err());
        assert!(comprobar_respuesta(&k, &m, 200, b"ok", None).is_err());
    }
}
