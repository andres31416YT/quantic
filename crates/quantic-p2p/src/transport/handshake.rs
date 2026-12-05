//! Apretón de manos híbrido.
use quantic_crypto::{kdf::kmac256, kem};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf, split};

use super::cipher::{FrameReader, FrameWriter, TransportError};

/// Conexión cifrada lista.
pub struct Session<S> {
    /// Lectura.
    pub reader: FrameReader<ReadHalf<S>>,
    /// Escritura.
    pub writer: FrameWriter<WriteHalf<S>>,
    /// Identificador de sesión (para detectar MITM comparándolo fuera de banda).
    pub session_id: [u8; 32],
}

fn keys(
    ss: &[u8],
    transcript: &[u8],
    initiator: bool,
) -> (
    zeroize::Zeroizing<[u8; 32]>,
    zeroize::Zeroizing<[u8; 32]>,
    [u8; 32],
) {
    let i2r = kmac256::<32>(ss, b"QTC-P2P-v1", &[b"i2r".as_slice(), transcript].concat());
    let r2i = kmac256::<32>(ss, b"QTC-P2P-v1", &[b"r2i".as_slice(), transcript].concat());
    let sid = *kmac256::<32>(ss, b"QTC-P2P-v1", &[b"sid".as_slice(), transcript].concat());
    if initiator {
        (i2r, r2i, sid)
    } else {
        (r2i, i2r, sid)
    }
}

/// Inicia el apretón de manos como cliente.
pub async fn connect<S: AsyncRead + AsyncWrite + Unpin>(
    mut io: S,
    magic: [u8; 4],
) -> Result<Session<S>, TransportError> {
    let (st, m1) = kem::Initiator::start()?;
    io.write_all(&magic).await?;
    io.write_all(&m1).await?;
    io.flush().await?;
    let mut m2 = vec![0u8; kem::MSG2_LEN];
    io.read_exact(&mut m2).await?;
    let ss = st.finish(&m2)?;
    let transcript = [magic.as_slice(), &m1, &m2].concat();
    let (send, recv, session_id) = keys(&ss[..], &transcript, true);
    let (r, w) = split(io);
    Ok(Session {
        reader: FrameReader::new(r, recv),
        writer: FrameWriter::new(w, send),
        session_id,
    })
}

/// Acepta un apretón de manos como servidor. Una red equivocada corta antes de gastar CPU.
pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
    mut io: S,
    magic: [u8; 4],
) -> Result<Session<S>, TransportError> {
    let mut m = [0u8; 4];
    io.read_exact(&mut m).await?;
    if m != magic {
        return Err(TransportError::BadFrame);
    }
    let mut m1 = vec![0u8; kem::MSG1_LEN];
    io.read_exact(&mut m1).await?;
    let (m2, ss) = kem::respond(&m1)?;
    io.write_all(&m2).await?;
    io.flush().await?;
    let transcript = [magic.as_slice(), &m1, &m2].concat();
    let (send, recv, session_id) = keys(&ss[..], &transcript, false);
    let (r, w) = split(io);
    Ok(Session {
        reader: FrameReader::new(r, recv),
        writer: FrameWriter::new(w, send),
        session_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn canal_cifrado_extremo_a_extremo() {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let magic = *b"QTI\x03";
        let (ca, cb) = tokio::join!(connect(a, magic), accept(b, magic));
        let (mut ca, mut cb) = (ca.unwrap(), cb.unwrap());
        assert_eq!(ca.session_id, cb.session_id);
        ca.writer.send(b"version").await.unwrap();
        assert_eq!(cb.reader.recv().await.unwrap(), b"version");
        cb.writer.send(b"verack").await.unwrap();
        assert_eq!(ca.reader.recv().await.unwrap(), b"verack");
    }

    #[tokio::test]
    async fn red_equivocada_se_rechaza() {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let (_, cb) = tokio::join!(connect(a, *b"QTI\x01"), accept(b, *b"QTI\x02"));
        assert!(cb.is_err());
    }
}
