//! Núcleo de la cartera web (`docs/cartera-web.md`). Corre **en el navegador**, compilado a
//! WebAssembly: la frase y las llaves no salen de aquí. La derivación, la elección de monedas y
//! la firma híbrida (Schnorr + ML-DSA-87) son las de `quantic-cli`; este crate no implementa
//! criptografía.
//!
//! Mainnet está bloqueada: [`red`] es la única puerta y solo acepta testnet y regtest.
#![forbid(unsafe_code)]

pub mod almacen;
pub mod sesion;
#[cfg(target_family = "wasm")]
mod wasm;

use quantic_consensus::{ChainParams, Network};

/// Parámetros de la red `nombre`. Mainnet se rechaza.
pub fn red(nombre: &str) -> anyhow::Result<ChainParams> {
    match Network::from_name(nombre) {
        Some(Network::Mainnet) => anyhow::bail!(
            "la cartera web no funciona en mainnet: en esta etapa es solo para testnet y regtest"
        ),
        Some(n) => Ok(ChainParams::for_network(n)),
        None => anyhow::bail!("red desconocida: {nombre}"),
    }
}

/// Código QR de `texto`: lado en módulos y, fila por fila, `1` (oscuro) o `0`.
pub fn qr(texto: &str) -> anyhow::Result<(i32, String)> {
    let q = qrcodegen::QrCode::encode_text(texto, qrcodegen::QrCodeEcc::Medium)
        .map_err(|_| anyhow::anyhow!("demasiado largo para un QR"))?;
    let n = q.size();
    let celdas = (0..n * n).map(|i| if q.get_module(i % n, i / n) { '1' } else { '0' });
    Ok((n, celdas.collect()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn mainnet_bloqueada() {
        assert!(
            red("mainnet")
                .err()
                .unwrap()
                .to_string()
                .contains("no funciona en mainnet")
        );
        assert!(red("Mainnet").is_err() && red("").is_err());
        assert_eq!(red("testnet").unwrap().hrp, "tqt");
        assert_eq!(red("regtest").unwrap().hrp, "rqt");
    }

    #[test]
    fn qr_cuadrado_con_sus_marcas() {
        let (n, c) = qr(&format!("rqt1{}", "q".repeat(85))).unwrap();
        assert_eq!(c.len() as i32, n * n);
        // Esquina de posición: 7 módulos oscuros y uno claro.
        assert!(c.starts_with("11111110"));
    }
}
