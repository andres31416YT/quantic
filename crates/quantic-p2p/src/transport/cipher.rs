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
        self.io.write_all(&len).await?;
        self.io.write_all(&body).await?;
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
