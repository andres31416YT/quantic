//! Estimador de propina, al estilo del de Bitcoin Core.
//!
//! Cada tx que entra a la mempool se anota con su propina por vbyte y la altura. Cuando se mina
//! se cuenta en cuántos bloques confirmó; si pasan [`MAX_TARGET`] bloques sin minarse cuenta
//! como fallo. Las cuentas van por cubetas de propina (de 1 a 10⁸ quanta/vB, cada una 20 %
//! más ancha que la anterior) y decaen un 0,2 % por bloque (vida media ~350 bloques, ~12 h).
//!
//! [`FeeEstimator::estimate`]`(n)` devuelve la menor propina por vbyte con la que ≥ 85 % de las
//! tx confirmaron en ≤ `n` bloques, recorriendo las cubetas de la más cara a la más barata.
//! Objetivos admitidos: 1, 3, 6 y 12 bloques. Sin datos suficientes devuelve `None`: nunca se
//! inventa una propina.
//!
//! La tarifa base no se estima: es la del próximo bloque, que se conoce con certeza.
//!
//! **Archivo** `fee_estimates.dat`: `QFEE`, versión (1 B), cantidad de cubetas (u16), por cubeta
//! el total y las 12 cuentas de confirmados (f64 en little endian), la altura (u64) y
//! SHA3-384 de todo lo anterior. Se rechaza entero si algo no cuadra.
use std::collections::HashMap;

use quantic_crypto::hash::sha3_384;
use quantic_primitives::Hash48;

/// Objetivos admitidos, en bloques.
pub const TARGETS: [u32; 4] = [1, 3, 6, 12];
/// Mayor objetivo que se sigue.
pub const MAX_TARGET: usize = 12;
/// Tx que se siguen a la vez (tope de memoria).
pub const MAX_TRACKED: usize = 100_000;
const DECAY: f64 = 0.998;
const SUCCESS: f64 = 0.85;
/// Muestras (con decaimiento) que necesita un rango de cubetas para opinar.
const MIN_SAMPLES: f64 = 4.0;
const FACTOR: f64 = 1.2;
const MAX_RATE: f64 = 1e8;
const MAGIC: [u8; 4] = *b"QFEE";
const VERSION: u8 = 1;

fn bounds() -> Vec<f64> {
    let mut v = vec![1.0];
    while let Some(&last) = v.last() {
        if last * FACTOR > MAX_RATE {
            break;
        }
        v.push(last * FACTOR);
    }
    v
}

/// Estimador.
#[derive(Clone, Debug, PartialEq)]
pub struct FeeEstimator {
    bounds: Vec<f64>,
    total: Vec<f64>,
    conf: Vec<[f64; MAX_TARGET]>,
    tracked: HashMap<Hash48, (u64, usize)>,
    height: u64,
}

impl Default for FeeEstimator {
    fn default() -> Self {
        let bounds = bounds();
        let n = bounds.len();
        Self {
            bounds,
            total: vec![0.0; n],
            conf: vec![[0.0; MAX_TARGET]; n],
            tracked: HashMap::new(),
            height: 0,
        }
    }
}

/// Archivo de estimaciones dañado o de otra versión.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("fee_estimates.dat inválido: {0}")]
pub struct DecodeError(pub &'static str);

impl FeeEstimator {
    fn bucket(&self, rate: u64) -> usize {
        let r = rate as f64;
        self.bounds.iter().rposition(|b| *b <= r).unwrap_or(0)
    }

    /// Altura del último bloque visto.
    pub fn height(&self) -> u64 {
        self.height
    }

    /// Una tx entró a la mempool con la punta en `height`.
    pub fn track(&mut self, txid: Hash48, height: u64, tip_rate: u64) {
        if self.tracked.len() < MAX_TRACKED {
            let b = self.bucket(tip_rate);
            self.tracked.insert(txid, (height, b));
        }
    }

    /// Salió sin minarse (reemplazo, desalojo): no cuenta.
    pub fn forget(&mut self, txid: &Hash48) {
        self.tracked.remove(txid);
    }

    /// Bloque nuevo a la altura `height`: decaen las cuentas y lo que lleva más de
    /// [`MAX_TARGET`] bloques cuenta como fallo. Llamar antes de [`Self::mined`].
    pub fn begin_block(&mut self, height: u64) {
        if height <= self.height {
            // Reorganización o repetición: no se cuenta dos veces.
            self.height = height;
            return;
        }
        self.height = height;
        for t in &mut self.total {
            *t *= DECAY;
        }
        for c in &mut self.conf {
            for x in c.iter_mut() {
                *x *= DECAY;
            }
        }
        let mut failed = Vec::new();
        self.tracked.retain(|_, (h, b)| {
            let keep = height.saturating_sub(*h) <= MAX_TARGET as u64;
            if !keep {
                failed.push(*b);
            }
            keep
        });
        for b in failed {
            if let Some(t) = self.total.get_mut(b) {
                *t += 1.0;
            }
        }
    }

    /// Una tx seguida se minó a la altura `height`.
    pub fn mined(&mut self, txid: &Hash48, height: u64) {
        let Some((h, b)) = self.tracked.remove(txid) else {
            return;
        };
        let blocks = height.saturating_sub(h).max(1) as usize;
        if let Some(t) = self.total.get_mut(b) {
            *t += 1.0;
        }
        if blocks <= MAX_TARGET
            && let Some(c) = self.conf.get_mut(b)
        {
            for x in &mut c[blocks - 1..] {
                *x += 1.0;
            }
        }
    }

    /// Menor propina por vbyte que confirmó en ≤ `target` bloques con ≥ 85 % de éxito. El
    /// objetivo se sube al admitido más cercano (1, 3, 6 o 12); más de 12 usa 12.
    pub fn estimate(&self, target: u32) -> Option<u64> {
        let t = TARGETS
            .iter()
            .copied()
            .find(|x| *x >= target.max(1))
            .unwrap_or(MAX_TARGET as u32) as usize;
        let mut best = None;
        let (mut ok, mut all) = (0.0, 0.0);
        for b in (0..self.bounds.len()).rev() {
            ok += self.conf[b][t - 1];
            all += self.total[b];
            if all >= MIN_SAMPLES {
                if ok / all >= SUCCESS {
                    best = Some(b);
                    ok = 0.0;
                    all = 0.0;
                } else {
                    break;
                }
            }
        }
        best.map(|b| (self.bounds[b].ceil() as u64).max(1))
    }

    /// Serializa (formato del archivo).
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::new();
        o.extend_from_slice(&MAGIC);
        o.push(VERSION);
        o.extend_from_slice(&(self.bounds.len() as u16).to_le_bytes());
        for b in 0..self.bounds.len() {
            o.extend_from_slice(&self.total[b].to_le_bytes());
            for x in &self.conf[b] {
                o.extend_from_slice(&x.to_le_bytes());
            }
        }
        o.extend_from_slice(&self.height.to_le_bytes());
        let sum = sha3_384(&o);
        o.extend_from_slice(&sum.0);
        o
    }

    /// Lee el archivo. Estricto: tamaño exacto, versión, suma y cuentas coherentes
    /// (finitas, ≥ 0, crecientes con el objetivo y ≤ total).
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut e = Self::default();
        let n = e.bounds.len();
        let body_len = 4 + 1 + 2 + n * (1 + MAX_TARGET) * 8 + 8;
        if bytes.len() != body_len + 48 {
            return Err(DecodeError("tamaño"));
        }
        let (body, sum) = bytes.split_at(body_len);
        if sha3_384(body).0[..] != *sum {
            return Err(DecodeError("suma de control"));
        }
        if body[..4] != MAGIC {
            return Err(DecodeError("magia"));
        }
        if body[4] != VERSION {
            return Err(DecodeError("versión"));
        }
        if usize::from(u16::from_le_bytes([body[5], body[6]])) != n {
            return Err(DecodeError("cubetas"));
        }
        let mut pos = 7;
        let mut f = || {
            let mut a = [0u8; 8];
            a.copy_from_slice(&body[pos..pos + 8]);
            pos += 8;
            f64::from_le_bytes(a)
        };
        for b in 0..n {
            let total = f();
            if !total.is_finite() || total < 0.0 {
                return Err(DecodeError("total"));
            }
            e.total[b] = total;
            let mut prev = 0.0;
            for t in 0..MAX_TARGET {
                let x = f();
                if !x.is_finite() || x < prev || x > total * (1.0 + 1e-9) + 1e-9 {
                    return Err(DecodeError("cuentas"));
                }
                e.conf[b][t] = x;
                prev = x;
            }
        }
        let mut h = [0u8; 8];
        h.copy_from_slice(&body[body_len - 8..]);
        e.height = u64::from_le_bytes(h);
        Ok(e)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn id(n: u32) -> Hash48 {
        let mut h = [0u8; 48];
        h[..4].copy_from_slice(&n.to_le_bytes());
        Hash48(h)
    }

    /// Cada bloque: 10 tx a 50 quanta/vB que confirman en el siguiente y 10 a 2 que no
    /// confirman nunca.
    fn trained() -> FeeEstimator {
        let mut e = FeeEstimator::default();
        let mut n = 0;
        let mut pending = Vec::new();
        for h in 1..=200u64 {
            e.begin_block(h);
            for x in pending.drain(..) {
                e.mined(&x, h);
            }
            for _ in 0..10 {
                e.track(id(n), h, 50);
                pending.push(id(n));
                n += 1;
            }
            for _ in 0..10 {
                e.track(id(n), h, 2);
                n += 1;
            }
        }
        e
    }

    #[test]
    fn sin_datos_no_estima() {
        assert_eq!(FeeEstimator::default().estimate(1), None);
    }

    #[test]
    fn estima_la_cubeta_que_confirma() {
        let e = trained();
        let r = e.estimate(1).unwrap();
        assert!((40..=50).contains(&r), "estimó {r}");
        // Con 12 bloques tampoco basta 2: nunca confirman.
        assert!(e.estimate(12).unwrap() > 2);
    }

    #[test]
    fn objetivos_se_redondean_hacia_arriba() {
        let e = trained();
        assert_eq!(e.estimate(2), e.estimate(3));
        assert_eq!(e.estimate(100), e.estimate(12));
    }

    #[test]
    fn archivo_ida_y_vuelta_y_rechazos() {
        let e = trained();
        let b = e.encode();
        let d = FeeEstimator::decode(&b).unwrap();
        assert_eq!(d.estimate(1), e.estimate(1));
        assert_eq!(d.height(), 200);
        // Un bit cambiado: falla la suma.
        let mut bad = b.clone();
        bad[20] ^= 1;
        assert_eq!(
            FeeEstimator::decode(&bad),
            Err(DecodeError("suma de control"))
        );
        // Otra versión con suma correcta.
        let mut v2 = b[..b.len() - 48].to_vec();
        v2[4] = 2;
        let s = sha3_384(&v2);
        v2.extend_from_slice(&s.0);
        assert_eq!(FeeEstimator::decode(&v2), Err(DecodeError("versión")));
        assert_eq!(
            FeeEstimator::decode(&b[..b.len() - 1]),
            Err(DecodeError("tamaño"))
        );
    }

    #[test]
    fn cuentas_incoherentes_se_rechazan() {
        let mut e = FeeEstimator::default();
        e.total[3] = 1.0;
        e.conf[3] = [2.0; MAX_TARGET];
        assert_eq!(
            FeeEstimator::decode(&e.encode()),
            Err(DecodeError("cuentas"))
        );
    }
}
