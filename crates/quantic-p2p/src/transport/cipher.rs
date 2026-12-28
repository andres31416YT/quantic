//! Cifrado de tramas con ChaCha20-Poly1305 y rotación de llaves.
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::Aead};
use quantic_crypto::kdf::kmac256;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

use crate::MAX_MESSAGE_BYTES;

/// Tramas por llave antes de rotar.
pub const REKEY_INTERVAL: u64 = 1 << 20;

/// Error de transporte.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    /// E/S.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// Fallo de autenticación o trama inválida: se corta la conexión.
    #[error("trama inválida")]
    BadFrame,
    /// Criptografía.
    #[error("cripto: {0}")]
    Crypto(#[from] quantic_crypto::CryptoError),
}

struct Dir {
    key: Zeroizing<[u8; 32]>,
    counter: u64,
}

impl Dir {
    fn new(key: Zeroizing<[u8; 32]>) -> Self {
        Self { key, counter: 0 }
    }
    fn next(&mut self) -> (ChaCha20Poly1305, Nonce) {
        if self.counter > 0 && self.counter.is_multiple_of(REKEY_INTERVAL) {
            self.key = kmac256::<32>(
                &self.key[..],
                b"QTC-P2P-REKEY-v1",
                &self.counter.to_le_bytes(),
            );
        }
        let mut n = [0u8; 12];
        n[4..].copy_from_slice(&self.counter.to_le_bytes());
        self.counter += 1;
        (ChaCha20Poly1305::new((&*self.key).into()), Nonce::from(n))
    }
}

/// Lado de escritura.
pub struct FrameWriter<W> {
    io: W,
    dir: Dir,
}

/// Lado de lectura.
pub struct FrameReader<R> {
    io: R,
    dir: Dir,
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    pub(crate) fn new(io: W, key: Zeroizing<[u8; 32]>) -> Self {
        Self {
            io,
            dir: Dir::new(key),
        }
    }
    /// Envía una trama cifrada.
    pub async fn send(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        if payload.len() > MAX_MESSAGE_BYTES {
            return Err(TransportError::BadFrame);
        }
        let (c, n) = self.dir.next();
        let len = c
            .encrypt(&n, &(payload.len() as u32).to_le_bytes()[..])
            .map_err(|_| TransportError::BadFrame)?;
        let (c, n) = self.dir.next();
        let body = c
            .encrypt(&n, payload)
            .map_err(|_| TransportError::BadFrame)?;
        // Una sola escritura: los mismos bytes en el mismo orden (largo cifrado y después el
        // cuerpo, con los nonces de siempre). En dos, la segunda podía esperar al ACK de la
        // primera (Nagle con ACK diferido, unos 40 ms).
        let mut trama = Vec::with_capacity(len.len() + body.len());
        trama.extend_from_slice(&len);
        trama.extend_from_slice(&body);
        self.io.write_all(&trama).await?;
        self.io.flush().await?;
        Ok(())
    }
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub(crate) fn new(io: R, key: Zeroizing<[u8; 32]>) -> Self {
        Self {
            io,
            dir: Dir::new(key),
        }
    }
    /// Recibe y autentica una trama.
    pub async fn recv(&mut self) -> Result<Vec<u8>, TransportError> {
        let mut hdr = [0u8; 4 + 16];
        self.io.read_exact(&mut hdr).await?;
        let (c, n) = self.dir.next();
        let len = c
            .decrypt(&n, &hdr[..])
            .map_err(|_| TransportError::BadFrame)?;
        let len = u32::from_le_bytes(
            len.as_slice()
                .try_into()
                .map_err(|_| TransportError::BadFrame)?,
        ) as usize;
        if len > MAX_MESSAGE_BYTES {
            return Err(TransportError::BadFrame);
        }
        let mut body = vec![0u8; len + 16];
        self.io.read_exact(&mut body).await?;
        let (c, n) = self.dir.next();
        c.decrypt(&n, body.as_slice())
            .map_err(|_| TransportError::BadFrame)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::{
        pin::Pin,
        task::{Context, Poll},
    };

    use super::*;

    /// Escritor que cuenta las llamadas a `poll_write` y guarda los bytes.
    #[derive(Default)]
    struct Contador {
        escrituras: usize,
        bytes: Vec<u8>,
    }

    impl AsyncWrite for Contador {
        fn poll_write(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            self.escrituras += 1;
            self.bytes.extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn cada_trama_sale_en_una_sola_escritura_con_los_mismos_bytes() {
        let llave = Zeroizing::new([7u8; 32]);
        let mut w = FrameWriter::new(Contador::default(), llave.clone());
        let mensajes: [&[u8]; 3] = [b"", b"hola", &[9u8; 5000]];
        for (i, m) in mensajes.iter().enumerate() {
            w.send(m).await.unwrap();
            assert_eq!(
                w.io.escrituras,
                i + 1,
                "la trama {i} salió en más de una escritura"
            );
        }
        // Los bytes son los de siempre: largo cifrado con un nonce y cuerpo con el siguiente.
        let mut d = Dir::new(llave.clone());
        let mut esperado = Vec::new();
        for m in mensajes {
            let (c, n) = d.next();
            esperado.extend(c.encrypt(&n, &(m.len() as u32).to_le_bytes()[..]).unwrap());
            let (c, n) = d.next();
            esperado.extend(c.encrypt(&n, m).unwrap());
        }
        assert_eq!(w.io.bytes, esperado);
        // Y el otro lado las lee igual.
        let mut r = FrameReader::new(&w.io.bytes[..], llave);
        for m in mensajes {
            assert_eq!(r.recv().await.unwrap(), m);
        }
    }
}
