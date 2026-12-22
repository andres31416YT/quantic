//! Transacciones pendientes y el estado con todas ellas ya aplicadas.
//!
//! Antes, cada `POST /tx` volvía a aplicar todas las pendientes sobre el estado del último lote
//! (verificando otra vez cada firma) para probar la nueva: con 1 000 pendientes eso costaba
//! cientos de milisegundos por petición. Aquí el estado con las pendientes aplicadas se guarda
//! en memoria, y una transacción nueva se prueba sobre él, con las mismas reglas
//! (`Estado::aplicar` de `quantic-l2-federada`: firma, nonce y saldo).
//!
//! El estado se recalcula desde cero, sobre el del último lote, al arrancar, al armar un lote y
//! cuando cambia la punta de la cadena (por ejemplo, en una reorganización): así nunca se aleja
//! de lo que daría aplicar todo otra vez.

use quantic_l2_federada::{CadenaBase, Estado, Firmada, TxError};
use quantic_primitives::OutPoint;

/// Las pendientes no pueden acreditar depósitos: eso lo hace solo el lote.
pub(crate) struct SinDepositos;

impl CadenaBase for SinDepositos {
    fn confirmaciones_del_barrido(&self, _: &OutPoint) -> Option<u32> {
        None
    }
}

/// Por qué no se aceptó una transacción.
#[derive(Debug)]
pub enum Rechazo {
    /// No vale sobre el estado con las pendientes.
    Tx(TxError),
    /// Valía, pero no se pudo guardar: no quedó pendiente.
    Disco(anyhow::Error),
}

/// Las pendientes, en orden, y el estado que resulta de aplicarlas.
pub struct Pendientes {
    lista: Vec<Firmada>,
    aplicado: Estado,
}

impl Pendientes {
    /// Aplica `lista` en orden sobre `base`. Las que no valen se descartan (como hacía
    /// `depurar`). Devuelve también cuántas se descartaron.
    pub fn recalcular(base: &Estado, lista: Vec<Firmada>) -> (Self, usize) {
        let mut aplicado = base.clone();
        let antes = lista.len();
        let lista: Vec<Firmada> = lista
            .into_iter()
            .filter(|t| aplicado.aplicar(t, &SinDepositos).is_ok())
            .collect();
        let fuera = antes - lista.len();
        (Self { lista, aplicado }, fuera)
    }

    /// Vuelve a calcular el estado desde `base` con las mismas pendientes.
    pub fn rehacer(&mut self, base: &Estado) -> usize {
        let lista = std::mem::take(&mut self.lista);
        let (nuevo, fuera) = Self::recalcular(base, lista);
        *self = nuevo;
        fuera
    }

    /// Deja solo las pendientes que cumplen `f` y recalcula desde `base`.
    pub fn retener(&mut self, base: &Estado, f: impl FnMut(&Firmada) -> bool) -> usize {
        self.lista.retain(f);
        self.rehacer(base)
    }

    /// Las pendientes, en el orden en que se aceptaron.
    pub fn lista(&self) -> &[Firmada] {
        &self.lista
    }

    /// Cuántas hay.
    pub fn len(&self) -> usize {
        self.lista.len()
    }

    /// Si no hay ninguna.
    pub fn is_empty(&self) -> bool {
        self.lista.is_empty()
    }

    /// El estado del último lote con todas las pendientes aplicadas.
    pub fn aplicado(&self) -> &Estado {
        &self.aplicado
    }

    /// Prueba `t` sobre el estado con las pendientes. Si vale, la guarda con `guardar`, y solo
    /// si eso sale bien la deja pendiente. Si no vale o no se guarda, todo queda como estaba.
    pub fn aceptar(
        &mut self,
        t: Firmada,
        guardar: impl FnOnce(&Firmada) -> anyhow::Result<()>,
    ) -> Result<(), Rechazo> {
        let mut nuevo = self.aplicado.clone();
        nuevo.aplicar(&t, &SinDepositos).map_err(Rechazo::Tx)?;
        guardar(&t).map_err(Rechazo::Disco)?;
        self.aplicado = nuevo;
        self.lista.push(t);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use quantic_crypto::hybrid;
    use quantic_l2_federada::{Configuracion, Tx};
    use quantic_primitives::Hash48;
    use quantic_script::leaf::policy_key_hash;

    use super::*;
    use crate::llave_de_prueba;

    /// Acredita cualquier depósito: solo para fondear las cuentas de la prueba.
    struct Firme;
    impl CadenaBase for Firme {
        fn confirmaciones_del_barrido(&self, _: &OutPoint) -> Option<u32> {
            Some(u32::MAX)
        }
    }

    /// Generador determinista (xorshift64*): las secuencias se repiten con la misma semilla.
    struct Azar(u64);
    impl Azar {
        fn sig(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn hasta(&mut self, n: usize) -> usize {
            (self.sig() % n as u64) as usize
        }
    }

    fn llave(n: u8) -> hybrid::SecretKey {
        llave_de_prueba(&[n; 32]).unwrap()
    }

    fn id(n: u8) -> Hash48 {
        policy_key_hash(&llave(n).public())
    }

    const CUENTAS: [u8; 3] = [200, 201, 202];
    const NONCES: u64 = 10;

    /// Estado con las tres cuentas fondeadas, y un montón de transacciones firmadas: para cada
    /// cuenta y nonce, una que alcanza, una que no alcanza y un retiro.
    fn preparar() -> (Estado, Vec<Firmada>) {
        let fed = Hash48([9; 48]);
        let mut base = Estado::nuevo(Configuracion {
            federacion: fed,
            miembros: (1..=3u8).map(id).collect(),
            k: 2,
            cuenta_tarifas: id(250),
            confirmaciones_deposito: quantic_l2_federada::CONFIRMACIONES_MIN,
        })
        .unwrap();
        for (i, c) in CUENTAS.iter().enumerate() {
            let deposito = Firmada {
                tx: Tx::Deposito {
                    a: id(*c),
                    origen: OutPoint {
                        txid: Hash48([i as u8 + 1; 48]),
                        vout: 0,
                    },
                    // La cuenta 202 alcanza para pocas: así hay rechazos por saldo.
                    monto: if *c == 202 { 25_000 } else { 10_000_000 },
                },
                firma: None,
            };
            base.aplicar(&deposito, &Firme).unwrap();
        }
        let mut pool = Vec::new();
        for c in CUENTAS {
            for nonce in 0..NONCES {
                for (k, tx) in [
                    Tx::Transferencia {
                        de: id(c),
                        a: id(CUENTAS[(nonce as usize) % 3]),
                        monto: 5_000,
                        tarifa: 1_000,
                        nonce,
                    },
                    Tx::Transferencia {
                        de: id(c),
                        a: id(210),
                        monto: 900_000_000,
                        tarifa: 1_000,
                        nonce,
                    },
                    Tx::Retiro {
                        de: id(c),
                        destino: Hash48([7; 48]),
                        monto: 3_000,
                        tarifa: 1_000,
                        nonce,
                    },
                ]
                .into_iter()
                .enumerate()
                {
                    if k == 1 && nonce % 3 != 0 {
                        continue;
                    }
                    pool.push(Firmada::firmar(tx, &llave(c), &fed).unwrap());
                }
            }
        }
        (base, pool)
    }

    /// Lo que hacía el servicio antes: aplicar todas las pendientes y después la nueva.
    fn vale_como_antes(base: &Estado, pendientes: &[Firmada], t: &Firmada) -> bool {
        let mut e = base.clone();
        for p in pendientes {
            e.aplicar(p, &SinDepositos).unwrap();
        }
        e.aplicar(t, &SinDepositos).is_ok()
    }

    /// El estado recalculado desde cero; todas las pendientes tienen que valer.
    fn desde_cero(base: &Estado, pendientes: &[Firmada]) -> Estado {
        let mut e = base.clone();
        for p in pendientes {
            e.aplicar(p, &SinDepositos).unwrap();
        }
        e
    }

    #[test]
    fn el_estado_en_memoria_es_igual_al_recalculado_en_secuencias_aleatorias() {
        let (base0, pool) = preparar();
        let mut aceptadas_total = 0;
        let mut rechazadas_total = 0;
        for semilla in 1..=12u64 {
            let mut azar = Azar(semilla.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut base = base0.clone();
            let (mut p, fuera) = Pendientes::recalcular(&base, Vec::new());
            assert_eq!(fuera, 0);
            // Lo que el servicio de antes tendría como pendientes.
            let mut referencia: Vec<Firmada> = Vec::new();
            for _ in 0..120 {
                match azar.hasta(20) {
                    // Una transacción nueva; a veces el disco falla.
                    0..=14 => {
                        // La mitad de las veces, una con el nonce que sigue en su cuenta: así
                        // hay aceptadas, no solo rechazos por nonce.
                        let t = if azar.hasta(2) == 0 {
                            let c = id(CUENTAS[azar.hasta(3)]);
                            let sigue = p.aplicado().cuenta(&c).nonce;
                            let candidatas: Vec<&Firmada> = pool
                                .iter()
                                .filter(|f| matches!(f.tx, Tx::Transferencia { de, nonce, .. } | Tx::Retiro { de, nonce, .. } if de == c && nonce == sigue))
                                .collect();
                            if candidatas.is_empty() {
                                pool[azar.hasta(pool.len())].clone()
                            } else {
                                candidatas[azar.hasta(candidatas.len())].clone()
                            }
                        } else {
                            pool[azar.hasta(pool.len())].clone()
                        };
                        let falla = azar.hasta(10) == 0;
                        let vale = vale_como_antes(&base, &referencia, &t);
                        let r = p.aceptar(t.clone(), |_| {
                            if falla {
                                anyhow::bail!("disco lleno (simulado)")
                            }
                            Ok(())
                        });
                        match (vale, falla, &r) {
                            (true, false, Ok(())) => {
                                referencia.push(t);
                                aceptadas_total += 1;
                            }
                            (true, true, Err(Rechazo::Disco(_))) => {}
                            (false, _, Err(Rechazo::Tx(_))) => rechazadas_total += 1,
                            _ => panic!("semilla {semilla}: vale={vale} falla={falla} {r:?}"),
                        }
                    }
                    // Un lote con las primeras `k`.
                    15..=16 => {
                        let k = azar.hasta(referencia.len() + 1);
                        base = desde_cero(&base, &referencia[..k]);
                        let incluidas: Vec<_> = referencia[..k].iter().map(Firmada::txid).collect();
                        p.retener(&base, |t| !incluidas.contains(&t.txid()));
                        referencia.drain(..k);
                    }
                    // Una pendiente que se cae (como un retiro que quedó bajo el mínimo): las
                    // que dependían de ella se descartan también.
                    17 => {
                        if !referencia.is_empty() {
                            let x = referencia[azar.hasta(referencia.len())].txid();
                            p.retener(&base, |t| t.txid() != x);
                            referencia.retain(|t| t.txid() != x);
                            let mut e = base.clone();
                            referencia.retain(|t| e.aplicar(t, &SinDepositos).is_ok());
                        }
                    }
                    // Un arranque o una reorganización: se recalcula todo.
                    _ => {
                        if azar.hasta(2) == 0 {
                            p = Pendientes::recalcular(&base, p.lista().to_vec()).0;
                        } else {
                            assert_eq!(p.rehacer(&base), 0);
                        }
                    }
                }
                assert_eq!(p.lista(), &referencia[..], "semilla {semilla}");
                assert_eq!(
                    *p.aplicado(),
                    desde_cero(&base, p.lista()),
                    "semilla {semilla}"
                );
            }
        }
        // La prueba ejercitó las dos ramas.
        assert!(aceptadas_total > 100, "{aceptadas_total}");
        assert!(rechazadas_total > 100, "{rechazadas_total}");
    }

    #[test]
    fn si_el_disco_falla_no_queda_pendiente() {
        let (base, pool) = preparar();
        let (mut p, _) = Pendientes::recalcular(&base, Vec::new());
        let t = pool[0].clone();
        let r = p.aceptar(t.clone(), |_| anyhow::bail!("sin espacio"));
        assert!(matches!(r, Err(Rechazo::Disco(_))));
        assert!(p.is_empty());
        assert_eq!(*p.aplicado(), base);
        // Y después se puede aceptar: el nonce no se gastó.
        p.aceptar(t, |_| Ok(())).unwrap();
        assert_eq!(p.len(), 1);
    }
}
