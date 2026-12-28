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

/// Lee el cuerpo de una respuesta sin pasar de `max` bytes, aunque no diga su largo.
pub async fn leer_limitado(mut r: reqwest::Response, max: usize) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        r.content_length().is_none_or(|l| l <= max as u64),
        "respuesta de más de {max} bytes"
    );
    let mut b = Vec::new();
    while let Some(trozo) = r.chunk().await? {
        anyhow::ensure!(
            b.len() + trozo.len() <= max,
            "respuesta de más de {max} bytes"
        );
        b.extend_from_slice(&trozo);
    }
    Ok(b)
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

    /// Un servidor que responde a cada conexión con `n` trozos de 1000 bytes, en HTTP/1.1
    /// `chunked` (sin `Content-Length`), o con el largo declarado si `n` es 0. Contesta un solo
    /// pedido por conexión y la cierra, así que lo dice (`Connection: close`): si no, el cliente
    /// podía guardar la conexión y mandar el pedido siguiente por ella justo cuando se cerraba
    /// («Connection reset by peer», como pasó en macOS).
    async fn servidor(n: usize) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut c, _)) = l.accept().await {
                let mut pedido = [0u8; 4096];
                let _ = c.read(&mut pedido).await;
                let mut r = Vec::new();
                if n == 0 {
                    r.extend_from_slice(
                        b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 5000\r\n\r\n",
                    );
                    r.extend_from_slice(&[1u8; 5000]);
                } else {
                    r.extend_from_slice(b"HTTP/1.1 200 OK\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n");
                    for _ in 0..n {
                        r.extend_from_slice(b"3e8\r\n");
                        r.extend_from_slice(&[7u8; 1000]);
                        r.extend_from_slice(b"\r\n");
                    }
                    r.extend_from_slice(b"0\r\n\r\n");
                }
                let _ = c.write_all(&r).await;
            }
        });
        url
    }

    #[tokio::test]
    async fn leer_limitado_corta_aunque_no_se_diga_el_largo() {
        let c = reqwest::Client::builder().no_proxy().build().unwrap();
        let poco = c.get(servidor(3).await).send().await.unwrap();
        assert!(poco.content_length().is_none());
        assert_eq!(leer_limitado(poco, 4000).await.unwrap().len(), 3000);
        let mucho = c.get(servidor(50).await).send().await.unwrap();
        assert!(mucho.content_length().is_none());
        assert!(leer_limitado(mucho, 4000).await.is_err());
        // Con el largo declarado, se rechaza antes de leer.
        let largo = servidor(0).await;
        assert!(
            leer_limitado(c.get(&largo).send().await.unwrap(), 4000)
                .await
                .is_err()
        );
        let r = c.get(&largo).send().await.unwrap();
        assert_eq!(leer_limitado(r, 5000).await.unwrap().len(), 5000);
    }

    #[test]
    fn pedido_y_respuesta() {
        let k = [7u8; 32];
        let c = pedido(&k, "POST", "/firmar", 1000, b"cuerpo");
        let m = comprobar_pedido(&k, "POST", "/firmar", b"cuerpo", Some(&c), 1030).unwrap();
        // Justo en el borde de la ventana, sí.
        for ahora in [1000 + VENTANA_S, 1000 - VENTANA_S] {
            comprobar_pedido(&k, "POST", "/firmar", b"cuerpo", Some(&c), ahora).unwrap();
        }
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
