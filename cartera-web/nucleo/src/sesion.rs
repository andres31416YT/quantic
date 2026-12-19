//! Cartera abierta: estado, preparar un envío y enviarlo. Todo lo de monedas y firmas es de
//! [`quantic_cli::cartera`].
use anyhow::{anyhow, ensure};
use quantic_cli::{
    cartera::{self, Cartera, Envio, Nodo, TASA_MAXIMA_POR_DEFECTO},
    monto::{format_qtic, format_signed, parse_qtic},
};
use quantic_crypto::ids;
use serde::Serialize;
use serde_json::json;

use crate::almacen::Secreto;

/// Movimientos que se muestran.
const MOVIMIENTOS: usize = 50;

/// Lo que se ve al abrir la cartera. Montos en QTIC.
#[derive(Serialize)]
pub struct Estado {
    /// Gastable ahora.
    pub confirmado: String,
    /// Coinbase que no madura todavía.
    pub inmaduro: String,
    /// Neto de la mempool, con signo.
    pub sin_confirmar: String,
    /// Primera dirección de recepción sin usar.
    pub direccion: String,
    /// Los últimos movimientos: id, altura, neto y confirmaciones.
    pub movimientos: Vec<(String, Option<u64>, String, u64)>,
}

/// Un envío ya firmado que espera la confirmación del usuario. Montos en QTIC.
#[derive(Serialize)]
pub struct Resumen {
    /// Id de la tx: lo que hay que devolver para enviarla.
    pub txid: String,
    /// Red.
    pub red: &'static str,
    /// Destino.
    pub destino: String,
    /// Lo que recibe el destino.
    pub monto: String,
    /// Comisión.
    pub tarifa: String,
    /// Comisión por vbyte (quanta).
    pub tasa: u64,
    /// Lo que sale de la cartera: monto más comisión.
    pub total: String,
    /// Cambio que vuelve.
    pub cambio: String,
}

/// Cartera abierta. Suelta las llaves al soltarse.
pub struct Sesion {
    cartera: Cartera,
    pendiente: Option<(String, Envio)>,
}

impl Sesion {
    /// Abre la cuenta 0 en `red` (nunca mainnet), la misma que usa `quantic-cli` por defecto.
    pub fn abrir(red: &str, s: &Secreto) -> anyhow::Result<Self> {
        Ok(Self {
            cartera: Cartera::new(crate::red(red)?, &s.frase, &s.bip39, 0)?,
            pendiente: None,
        })
    }

    /// La cartera, para leer sus direcciones.
    pub fn cartera(&self) -> &Cartera {
        &self.cartera
    }

    /// El nodo tiene que ser de la misma red y no estar en modo seguro.
    async fn comprobar_red(&self, nodo: &impl Nodo) -> anyhow::Result<()> {
        let i = nodo.call("getblockchaininfo", vec![]).await?;
        let red = self.cartera.params().network;
        ensure!(
            i["network"].as_str() == Some(&format!("{red:?}")),
            "el nodo del servidor no es de {}",
            red.name()
        );
        ensure!(
            i["safe_mode"] == json!(false),
            "el nodo está en modo seguro: espere antes de usar la cartera"
        );
        Ok(())
    }

    /// Saldo, dirección para recibir y últimos movimientos.
    pub async fn estado(&mut self, nodo: &impl Nodo) -> anyhow::Result<Estado> {
        self.comprobar_red(nodo).await?;
        let (movs, usadas) = self.cartera.historial(nodo).await?;
        let s = cartera::saldo(&self.cartera.monedas(nodo).await?);
        let libre = self
            .cartera
            .direcciones()
            .iter()
            .filter(|d| !d.change && !usadas.contains(&d.commitment))
            .min_by_key(|d| d.index)
            .ok_or_else(|| anyhow!("sin dirección libre"))?;
        // Primero lo que está en la mempool y después lo más nuevo.
        let mut movs: Vec<_> = movs.iter().collect();
        movs.sort_by_key(|m| std::cmp::Reverse(m.height.unwrap_or(u64::MAX)));
        Ok(Estado {
            confirmado: format_qtic(s.confirmado),
            inmaduro: format_qtic(s.inmaduro),
            sin_confirmar: format_signed(s.sin_confirmar),
            direccion: self.cartera.texto(libre)?,
            movimientos: movs
                .into_iter()
                .take(MOVIMIENTOS)
                .map(|m| {
                    let neto = format_signed(m.neto());
                    (m.txid.clone(), m.height, neto, m.confirmations)
                })
                .collect(),
        })
    }

    /// Arma y firma un envío de `monto` QTIC, **sin enviarlo**. Comprueba la dirección, la red y
    /// la comisión. Reemplaza al que estuviera pendiente.
    pub async fn preparar(
        &mut self,
        nodo: &impl Nodo,
        destino: &str,
        monto: &str,
    ) -> anyhow::Result<Resumen> {
        self.pendiente = None;
        // Antes de preguntar nada: una dirección de otra red o un monto raro se ven aquí.
        cartera::decodificar_destino(self.cartera.params(), destino)?;
        let quanta = parse_qtic(monto).map_err(|e| anyhow!(e))?;
        self.comprobar_red(nodo).await?;
        let e = self
            .cartera
            .preparar_envio(nodo, destino, quanta, None)
            .await?;
        ensure!(
            e.tasa <= TASA_MAXIMA_POR_DEFECTO,
            "la comisión que pide el servidor es demasiado alta ({} quanta/vB): no se firma",
            e.tasa
        );
        let txid = ids::txid(&e.tx).to_string();
        let r = Resumen {
            txid: txid.clone(),
            red: self.cartera.params().network.name(),
            destino: e.destino.clone(),
            monto: format_qtic(e.monto),
            tarifa: format_qtic(e.tarifa),
            tasa: e.tasa,
            total: format_qtic(e.monto.saturating_add(e.tarifa)),
            cambio: format_qtic(e.cambio),
        };
        self.pendiente = Some((txid, e));
        Ok(r)
    }

    /// Envía el pendiente, si es el que el usuario vio (`txid`). Se usa una sola vez: si falla,
    /// hay que preparar otro.
    pub async fn enviar(&mut self, nodo: &impl Nodo, txid: &str) -> anyhow::Result<String> {
        let (_, e) = self
            .pendiente
            .take()
            .filter(|(id, _)| id == txid)
            .ok_or_else(|| anyhow!("no hay un envío confirmado con ese id"))?;
        self.comprobar_red(nodo).await?;
        cartera::enviar(nodo, &e).await
    }
}
