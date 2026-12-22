//! Codificación binaria de lo que se guarda en disco y se publica: transacciones firmadas de la
//! L2 y publicaciones de lotes ([`crate::puente::Publicacion`]).
//!
//! Todos los campos son de largo fijo o van precedidos de su largo (u32 little-endian), y una
//! decodificación exige consumir todos los bytes. Los largos se comprueban contra lo que queda
//! antes de reservar memoria: un archivo o una petición maliciosa no puede pedir más de lo que
//! trae.

use quantic_crypto::{hybrid, mldsa, schnorr};
use quantic_primitives::{Decodable, Encodable, Hash48, OutPoint, Transaction};
use thiserror::Error;

use crate::{
    lote::{BYTES, EncabezadoLote, Lote},
    puente::{Deposito, Publicacion},
    tx::{Firmada, Tx},
};

/// Bytes de una llave pública híbrida.
pub const BYTES_LLAVE: usize = schnorr::PK_LEN + mldsa::PK_LEN;
/// Bytes de una firma híbrida.
pub const BYTES_FIRMA: usize = schnorr::SIG_LEN + mldsa::SIG_LEN;

/// Datos que no se pueden decodificar.
#[derive(Clone, Copy, Debug, Error, PartialEq, Eq)]
#[error("datos mal formados")]
pub struct MalFormado;

/// Cursor sobre los bytes.
struct Lector<'a>(&'a [u8]);

impl<'a> Lector<'a> {
    fn tomar(&mut self, n: usize) -> Result<&'a [u8], MalFormado> {
        if self.0.len() < n {
            return Err(MalFormado);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }

    fn u8(&mut self) -> Result<u8, MalFormado> {
        Ok(self.tomar(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, MalFormado> {
        let b = self.tomar(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, MalFormado> {
        let mut a = [0u8; 8];
        a.copy_from_slice(self.tomar(8)?);
        Ok(u64::from_le_bytes(a))
    }

    fn h48(&mut self) -> Result<Hash48, MalFormado> {
        Hash48::from_slice(self.tomar(48)?).ok_or(MalFormado)
    }

    /// Un largo que tiene que caber en lo que queda, contando `minimo` bytes por elemento.
    fn largo(&mut self, minimo: usize) -> Result<usize, MalFormado> {
        let n = usize::try_from(self.u32()?).map_err(|_| MalFormado)?;
        if n.saturating_mul(minimo.max(1)) > self.0.len() {
            return Err(MalFormado);
        }
        Ok(n)
    }

    fn fin(&self) -> Result<(), MalFormado> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(MalFormado)
        }
    }
}

fn largo(n: usize) -> [u8; 4] {
    u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes()
}

fn leer_tx(r: &mut Lector<'_>) -> Result<Tx, MalFormado> {
    Ok(match r.u8()? {
        t @ (1 | 2) => {
            let de = r.h48()?;
            let otro = r.h48()?;
            let monto = r.u64()?;
            let tarifa = r.u64()?;
            let nonce = r.u64()?;
            if t == 1 {
                Tx::Transferencia {
                    de,
                    a: otro,
                    monto,
                    tarifa,
                    nonce,
                }
            } else {
                Tx::Retiro {
                    de,
                    destino: otro,
                    monto,
                    tarifa,
                    nonce,
                }
            }
        }
        3 => {
            let a = r.h48()?;
            let txid = r.h48()?;
            let vout = r.u32()?;
            let monto = r.u64()?;
            Tx::Deposito {
                a,
                origen: OutPoint { txid, vout },
                monto,
            }
        }
        _ => return Err(MalFormado),
    })
}

fn leer_firmada(r: &mut Lector<'_>) -> Result<Firmada, MalFormado> {
    let tx = leer_tx(r)?;
    let firma = match r.u8()? {
        0 => None,
        1 => {
            let mut s = [0u8; schnorr::PK_LEN];
            s.copy_from_slice(r.tomar(schnorr::PK_LEN)?);
            let pk = hybrid::PublicKey {
                schnorr: s,
                mldsa: r.tomar(mldsa::PK_LEN)?.to_vec(),
            };
            let mut ss = [0u8; schnorr::SIG_LEN];
            ss.copy_from_slice(r.tomar(schnorr::SIG_LEN)?);
            let sig = hybrid::HybridSignature {
                schnorr: ss,
                mldsa: r.tomar(mldsa::SIG_LEN)?.to_vec(),
            };
            Some((pk, sig))
        }
        _ => return Err(MalFormado),
    };
    Ok(Firmada { tx, firma })
}

fn escribir_firmada(f: &Firmada, b: &mut Vec<u8>) {
    b.extend_from_slice(&f.tx.to_bytes());
    match &f.firma {
        None => b.push(0),
        Some((pk, s)) => {
            b.push(1);
            b.extend_from_slice(&pk.schnorr);
            b.extend_from_slice(&pk.mldsa);
            b.extend_from_slice(&s.schnorr);
            b.extend_from_slice(&s.mldsa);
        }
    }
}

/// Una transacción firmada de la L2.
pub fn firmada_a_bytes(f: &Firmada) -> Vec<u8> {
    let mut b = Vec::new();
    escribir_firmada(f, &mut b);
    b
}

/// Lee una transacción firmada; tiene que ocupar todos los bytes.
pub fn firmada_de_bytes(b: &[u8]) -> Result<Firmada, MalFormado> {
    let mut r = Lector(b);
    let f = leer_firmada(&mut r)?;
    r.fin()?;
    Ok(f)
}

fn leer_encabezado(r: &mut Lector<'_>) -> Result<EncabezadoLote, MalFormado> {
    let b = r.tomar(BYTES)?;
    let mut s = Lector(b);
    let version = s.u32()?;
    let federacion = s.h48()?;
    let numero = s.u64()?;
    let raiz_estado = s.h48()?;
    let raiz_txs = s.h48()?;
    let mut anterior = [0u8; 32];
    anterior.copy_from_slice(s.tomar(32)?);
    Ok(EncabezadoLote {
        version,
        federacion,
        numero,
        raiz_estado,
        raiz_txs,
        anterior,
    })
}

/// Una publicación: encabezado, transacciones, retiros, barridos y la transacción de lote.
pub fn publicacion_a_bytes(p: &Publicacion) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&p.lote.encabezado.to_bytes());
    b.extend_from_slice(&largo(p.lote.txs.len()));
    for t in &p.lote.txs {
        escribir_firmada(t, &mut b);
    }
    b.extend_from_slice(&largo(p.lote.retiros.len()));
    for (d, m) in &p.lote.retiros {
        b.extend_from_slice(&d.0);
        b.extend_from_slice(&m.to_le_bytes());
    }
    b.extend_from_slice(&largo(p.barridos.len()));
    for d in &p.barridos {
        b.extend_from_slice(&d.origen.txid.0);
        b.extend_from_slice(&d.origen.vout.to_le_bytes());
        b.extend_from_slice(&d.valor.to_le_bytes());
        b.extend_from_slice(&d.cuenta.0);
    }
    let tx = p.tx.to_bytes();
    b.extend_from_slice(&largo(tx.len()));
    b.extend_from_slice(&tx);
    b
}

/// Lee una publicación; tiene que ocupar todos los bytes.
pub fn publicacion_de_bytes(b: &[u8]) -> Result<Publicacion, MalFormado> {
    let mut r = Lector(b);
    let encabezado = leer_encabezado(&mut r)?;
    // Una transacción de la L2 ocupa al menos 110 bytes.
    let n = r.largo(110)?;
    let mut txs = Vec::with_capacity(n);
    for _ in 0..n {
        txs.push(leer_firmada(&mut r)?);
    }
    let n = r.largo(56)?;
    let mut retiros = Vec::with_capacity(n);
    for _ in 0..n {
        retiros.push((r.h48()?, r.u64()?));
    }
    let n = r.largo(108)?;
    let mut barridos = Vec::with_capacity(n);
    for _ in 0..n {
        let txid = r.h48()?;
        let vout = r.u32()?;
        let valor = r.u64()?;
        let cuenta = r.h48()?;
        barridos.push(Deposito {
            origen: OutPoint { txid, vout },
            valor,
            cuenta,
        });
    }
    let n = r.largo(1)?;
    let tx = Transaction::from_bytes(r.tomar(n)?).map_err(|_| MalFormado)?;
    r.fin()?;
    Ok(Publicacion {
        lote: Lote {
            encabezado,
            txs,
            retiros,
        },
        barridos,
        tx,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use quantic_primitives::{Amount, TxIn, TxOut, Witness, tx::Extension};

    use super::*;

    fn llave(n: u8) -> hybrid::SecretKey {
        hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[n; 32]).unwrap(),
            mldsa: mldsa::SecretKey::from_seed(&[n; 32]),
        }
    }

    fn ejemplo() -> Publicacion {
        let fed = Hash48([5; 48]);
        let sk = llave(1);
        let de = crate::tx::id_de(&sk.public());
        let pago = Tx::Transferencia {
            de,
            a: Hash48([2; 48]),
            monto: 7,
            tarifa: 1,
            nonce: 0,
        };
        let dep = Tx::Deposito {
            a: de,
            origen: OutPoint {
                txid: Hash48([3; 48]),
                vout: 4,
            },
            monto: 9,
        };
        Publicacion {
            lote: Lote {
                encabezado: EncabezadoLote {
                    version: 1,
                    federacion: fed,
                    numero: 3,
                    raiz_estado: Hash48([6; 48]),
                    raiz_txs: Hash48([7; 48]),
                    anterior: [8; 32],
                },
                txs: vec![
                    Firmada::firmar(pago, &sk, &fed).unwrap(),
                    Firmada {
                        tx: dep,
                        firma: None,
                    },
                ],
                retiros: vec![(Hash48([9; 48]), 5)],
            },
            barridos: vec![Deposito {
                origen: OutPoint {
                    txid: Hash48([1; 48]),
                    vout: 2,
                },
                valor: 10,
                cuenta: de,
            }],
            tx: Transaction {
                version: 2,
                inputs: vec![TxIn {
                    prevout: OutPoint {
                        txid: Hash48([4; 48]),
                        vout: 0,
                    },
                    sequence: u32::MAX,
                    witness: Witness(vec![vec![1, 2, 3]]),
                }],
                outputs: vec![TxOut::pay(Amount(5), Hash48([9; 48]))],
                lock_time: 0,
                extensions: vec![Extension::compromiso_l2([1; 32])],
            },
        }
    }

    #[test]
    fn ida_y_vuelta() {
        let p = ejemplo();
        let b = publicacion_a_bytes(&p);
        let q = publicacion_de_bytes(&b).unwrap();
        assert_eq!(q.lote, p.lote);
        assert_eq!(q.barridos, p.barridos);
        assert_eq!(q.tx, p.tx);
        for t in &p.lote.txs {
            assert_eq!(&firmada_de_bytes(&firmada_a_bytes(t)).unwrap(), t);
        }
    }

    #[test]
    fn rechaza_lo_mal_formado() {
        let b = publicacion_a_bytes(&ejemplo());
        // Cortado en cualquier punto, o con un byte de más.
        for n in 0..b.len() {
            assert_eq!(
                publicacion_de_bytes(&b[..n]).unwrap_err(),
                MalFormado,
                "{n}"
            );
        }
        let mut mas = b.clone();
        mas.push(0);
        assert!(publicacion_de_bytes(&mas).is_err());
        // Un largo enorme no reserva memoria: falla antes.
        let mut enorme = b[..BYTES].to_vec();
        enorme.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(publicacion_de_bytes(&enorme).is_err());
        // Tipo de transacción o marca de firma desconocidos.
        let f = firmada_a_bytes(&ejemplo().lote.txs[0]);
        let mut t = f.clone();
        t[0] = 9;
        assert!(firmada_de_bytes(&t).is_err());
        let mut m = f.clone();
        m[121] = 2;
        assert!(firmada_de_bytes(&m).is_err());
        assert!(firmada_de_bytes(&[]).is_err());
    }
}
