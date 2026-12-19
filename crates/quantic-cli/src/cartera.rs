//! Cartera de referencia sobre el RPC del nodo, sin archivo propio: todo sale de la frase de
//! 24 palabras y de lo que responde `quanticd` (`scanutxos`, `scanhistory`).
//!
//! * **Llaves:** SLIP-0021/SLIP-0027 (`docs/cartera.md`), ruta
//!   `m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/…/cambio/índice`. Cada dirección compromete la
//!   hoja A (híbrida Schnorr BIP-340 + ML-DSA-87) y la hoja B (recuperación SLH-DSA de la red).
//!   Un gasto normal firma con la hoja A: Schnorr **y** ML-DSA-87, las dos obligatorias.
//! * **Direcciones:** se revisan 20 de recepción y 20 de cambio; si se usa alguna cerca del
//!   final, se siguen derivando hasta tener 20 seguidas sin usar.
//! * **Envío:** solo monedas confirmadas, maduras y que no gasta ya otra tx de la mempool. El
//!   cambio va a la primera dirección de cambio sin usar; un cambio menor que
//!   [`CAMBIO_MINIMO`] va a la tarifa.
//! * Ni la frase ni las llaves se imprimen ni se guardan: los tipos que las contienen no
//!   implementan `Debug` ni `Display`.
use std::collections::{HashMap, HashSet};

use quantic_consensus::{ChainParams, Network};
use quantic_crypto::ids;
use quantic_primitives::{
    Amount, Encodable, Extension, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_wallet::{
    AccountKeys, Wallet, WalletPath, address,
    builder::{commitment, sign_input},
    qpsbt::Qpsbt,
};
use serde_json::{Value, json};

/// De dónde saca la cartera lo que dice el nodo: el RPC en `quantic-cli` (`rpc::Rpc`) o el
/// servidor de la cartera web en el navegador. Aquí solo pasan compromisos (direcciones) y tx ya
/// firmadas, nunca la frase ni las llaves.
pub trait Nodo {
    /// `result` del método, o el error del nodo.
    fn call(&self, method: &str, params: Vec<Value>)
    -> impl Future<Output = anyhow::Result<Value>>;
}

/// Direcciones seguidas sin usar que se revisan después de la última usada.
pub const GAP: u32 = 20;
/// Un cambio menor que esto (en quanta) no se crea: va a la tarifa.
pub const CAMBIO_MINIMO: u64 = 1_000;
/// Destinos de `enviar`: cada `--a dirección=monto` y cada línea `dirección,monto` del CSV
/// (montos en QTIC, hasta 8 decimales; se saltan las líneas vacías, las que empiezan con `#` y
/// una primera línea de encabezado `direccion,monto`). No decodifica las direcciones: eso lo
/// hace el envío, con la red.
pub fn leer_destinos(a: &[String], csv: Option<&str>) -> anyhow::Result<Vec<(String, u64)>> {
    let mut out = Vec::new();
    let par = |s: &str, sep: char, donde: &str| -> anyhow::Result<(String, u64)> {
        let (d, m) = s
            .split_once(sep)
            .ok_or_else(|| anyhow::anyhow!("{donde}: se espera dirección{sep}monto"))?;
        let m = crate::monto::parse_qtic(m.trim()).map_err(|e| anyhow::anyhow!("{donde}: {e}"))?;
        Ok((d.trim().to_string(), m))
    };
    for x in a {
        out.push(par(x, '=', &format!("--a {x}"))?);
    }
    if let Some(c) = csv {
        for (i, l) in c.lines().enumerate() {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let enc = l.to_lowercase();
            if i == 0
                && (enc.starts_with("direccion,")
                    || enc.starts_with("dirección,")
                    || enc.starts_with("address,"))
            {
                continue;
            }
            out.push(par(l, ',', &format!("CSV, línea {}", i + 1))?);
        }
    }
    if out.len() > MAX_DESTINOS {
        anyhow::bail!("más de {MAX_DESTINOS} destinos: divida el pago en varias tx");
    }
    Ok(out)
}

/// Tope de destinos de un envío.
pub const MAX_DESTINOS: usize = 1_000;
/// Tope de vbytes de una tx estándar (política de la mempool).
pub const MAX_VSIZE: u64 = 100_000;
/// Propina mínima de retransmisión (quanta por vbyte).
pub const PROPINA_MINIMA: u64 = 1;

/// Una dirección de la cartera.
#[derive(Clone)]
pub struct Direccion {
    /// Ruta.
    pub path: WalletPath,
    /// Compromiso (lo que va en la salida).
    pub commitment: Hash48,
    /// ¿Rama de cambio?
    pub change: bool,
    /// Índice en su rama.
    pub index: u32,
}

/// Una moneda de la cartera, confirmada o en la mempool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moneda {
    /// Salida.
    pub outpoint: OutPoint,
    /// Valor en quanta.
    pub value: u64,
    /// Compromiso.
    pub commitment: Hash48,
    /// Altura del bloque; `None` si está en la mempool.
    pub height: Option<u64>,
    /// Confirmaciones (0 en la mempool).
    pub confirmations: u64,
    /// ¿Coinbase?
    pub coinbase: bool,
    /// ¿Gastable por madurez? (siempre en las que no son coinbase)
    pub mature: bool,
    /// ¿La gasta ya una tx de la mempool?
    pub spent_in_mempool: bool,
}

/// Saldo en quanta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saldo {
    /// Confirmado y gastable (maduro y sin gastar en la mempool).
    pub confirmado: u64,
    /// Coinbase confirmada que todavía no madura.
    pub inmaduro: u64,
    /// Neto de la mempool: lo que entra sin confirmar menos lo confirmado que ya se gasta.
    pub sin_confirmar: i128,
}

/// Movimiento del historial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Movimiento {
    /// txid.
    pub txid: String,
    /// Altura; `None` si está en la mempool.
    pub height: Option<u64>,
    /// Confirmaciones.
    pub confirmations: u64,
    /// ¿Coinbase?
    pub coinbase: bool,
    /// Recibido por la cartera (quanta).
    pub received: u64,
    /// Gastado de la cartera (quanta).
    pub sent: u64,
}

impl Movimiento {
    /// Neto para la cartera.
    pub fn neto(&self) -> i128 {
        i128::from(self.received) - i128::from(self.sent)
    }
}

/// Transacción firmada, lista para confirmar y enviar.
pub struct Envio {
    /// La tx.
    pub tx: Transaction,
    /// Dirección de destino (con varios, «N destinos»).
    pub destino: String,
    /// Monto total a los destinos (quanta).
    pub monto: u64,
    /// Cada destino y su monto, en el orden de las salidas.
    pub destinos: Vec<(String, u64)>,
    /// Tarifa total (quanta).
    pub tarifa: u64,
    /// Tasa pedida (quanta por vbyte).
    pub tasa: u64,
    /// Cambio (quanta, 0 si no hay).
    pub cambio: u64,
    /// Dirección de cambio, si hay.
    pub direccion_cambio: Option<String>,
    /// Entradas.
    pub entradas: usize,
    /// vbytes.
    pub vsize: u64,
    /// Raíz publicada como compromiso L2 (extensión 0x0002, QIP-0003), si hay.
    pub compromiso_l2: Option<[u8; 32]>,
}

/// Lee una dirección de destino de la red `p`. Una dirección de otra red se rechaza con un
/// mensaje que dice de qué red es.
pub fn decodificar_destino(p: &ChainParams, s: &str) -> anyhow::Result<Hash48> {
    if let Some(c) = address::decode(p.hrp, s) {
        return Ok(c);
    }
    for n in Network::ALL {
        let o = ChainParams::for_network(n);
        if o.network != p.network && address::decode(o.hrp, s).is_some() {
            anyhow::bail!(
                "la dirección es de {} ({}1…), pero la red es {} ({}1…): no se envía",
                o.network.name(),
                o.hrp,
                p.network.name(),
                p.hrp
            );
        }
    }
    anyhow::bail!("dirección inválida para {}: {s}", p.network.name())
}

fn hex48(v: &Value) -> anyhow::Result<Hash48> {
    v.as_str()
        .and_then(|s| hex::decode(s).ok())
        .and_then(|b| Hash48::from_slice(&b))
        .ok_or_else(|| anyhow::anyhow!("respuesta del nodo con un hash inválido"))
}

/// Máximo de direcciones por consulta al nodo (`MAX_COMMITMENTS` de `scanutxos` y
/// `scanhistory`).
pub const MAX_POR_CONSULTA: usize = 1_000;

/// Cuáles de estos compromisos ya recibieron fondos, en un bloque o en la mempool
/// (`scanhistory`).
pub async fn recibieron(
    rpc: &impl Nodo,
    compromisos: &[Hash48],
) -> anyhow::Result<HashSet<Hash48>> {
    let lista: Vec<Value> = compromisos.iter().map(|c| json!(c.to_string())).collect();
    let r = rpc.call("scanhistory", vec![Value::Array(lista)]).await?;
    r["used"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("scanhistory sin `used`"))?
        .iter()
        .map(hex48)
        .collect()
}

/// Estado de una dirección para `address`: `None` si no se pudo consultar el nodo.
pub fn estado_direccion(recibio: Option<bool>) -> &'static str {
    match recibio {
        Some(true) => "YA RECIBIÓ FONDOS: no la reutilice",
        Some(false) => "sin usar",
        None => "sin consultar",
    }
}

fn num(v: &Value) -> anyhow::Result<u64> {
    v.as_u64()
        .ok_or_else(|| anyhow::anyhow!("respuesta del nodo con un número inválido"))
}

/// Saldo de una lista de monedas.
pub fn saldo(monedas: &[Moneda]) -> Saldo {
    let mut s = Saldo::default();
    for m in monedas {
        match m.height {
            Some(_) => {
                if m.spent_in_mempool {
                    s.sin_confirmar -= i128::from(m.value);
                } else if m.mature {
                    s.confirmado += m.value;
                } else {
                    s.inmaduro += m.value;
                }
            }
            None => {
                if !m.spent_in_mempool {
                    s.sin_confirmar += i128::from(m.value);
                }
            }
        }
    }
    s
}

/// Notas de una moneda para `listar-utxo`: por qué no se puede gastar ahora, o de dónde viene.
pub fn notas_moneda(m: &Moneda) -> Vec<&'static str> {
    let mut notas = Vec::new();
    if m.height.is_none() {
        notas.push("sin confirmar");
    }
    if m.coinbase {
        notas.push("coinbase");
    }
    if m.height.is_some() && !m.mature {
        notas.push("inmadura");
    }
    if m.spent_in_mempool {
        notas.push("gastada en la mempool");
    }
    notas
}

/// Salida de `listar-utxo`: una línea por moneda (`txid:vout  monto QTIC  N conf.  notas`, sin
/// notas si no hay) y una de total con lo gastable ahora (lo `confirmado` de [`saldo`]).
pub fn listar_monedas(ms: &[Moneda]) -> String {
    use crate::monto::format_qtic;
    if ms.is_empty() {
        return "(sin monedas)\n".to_string();
    }
    let mut out = String::new();
    for m in ms {
        let notas = notas_moneda(m);
        let mut l = format!(
            "{}:{}  {} QTIC  {} conf.",
            m.outpoint.txid,
            m.outpoint.vout,
            format_qtic(m.value),
            m.confirmations
        );
        if !notas.is_empty() {
            l.push_str("  ");
            l.push_str(&notas.join(", "));
        }
        out.push_str(&l);
        out.push('\n');
    }
    let total = ms.iter().fold(0u128, |t, m| t + u128::from(m.value));
    let total = u64::try_from(total).unwrap_or(u64::MAX);
    out.push_str(&format!(
        "total: {} QTIC en {} moneda{}; gastable ahora: {} QTIC\n",
        format_qtic(total),
        ms.len(),
        if ms.len() == 1 { "" } else { "s" },
        format_qtic(saldo(ms).confirmado)
    ));
    out
}

/// `listar-utxo --json`: una entrada por moneda, con los campos de [`Moneda`].
pub fn listar_monedas_json(ms: &[Moneda]) -> Value {
    Value::Array(
        ms.iter()
            .map(|m| {
                json!({
                    "txid": m.outpoint.txid.to_string(),
                    "vout": m.outpoint.vout,
                    "value": m.value,
                    "height": m.height,
                    "confirmations": m.confirmations,
                    "coinbase": m.coinbase,
                    "mature": m.mature,
                    "spent_in_mempool": m.spent_in_mempool,
                })
            })
            .collect(),
    )
}

/// Cartera de una frase y una cuenta en una red.
pub struct Cartera {
    params: ChainParams,
    wallet: Wallet,
    account: u32,
    direcciones: Vec<Direccion>,
}

impl Cartera {
    /// Abre la cartera de `phrase` (24 palabras) y la contraseña BIP-39 `passphrase` (vacía si
    /// no hay) en la red `params`.
    pub fn new(
        params: ChainParams,
        phrase: &str,
        passphrase: &str,
        account: u32,
    ) -> anyhow::Result<Self> {
        let wallet = Wallet::from_mnemonic(phrase, passphrase)?;
        let mut c = Self {
            params,
            wallet,
            account,
            direcciones: Vec::new(),
        };
        c.derivar(false, GAP)?;
        c.derivar(true, GAP)?;
        Ok(c)
    }

    /// Parámetros de la red.
    pub fn params(&self) -> &ChainParams {
        &self.params
    }

    fn cuantas(&self, change: bool) -> u32 {
        self.direcciones
            .iter()
            .filter(|d| d.change == change)
            .count() as u32
    }

    fn llaves(&self, path: &WalletPath) -> anyhow::Result<AccountKeys> {
        // Hoja de recuperación estándar de la red (S6), la misma de `address`.
        Ok(self.wallet.keys(path, self.params.recovery_params)?)
    }

    /// Deriva la rama hasta tener `n` direcciones.
    fn derivar(&mut self, change: bool, n: u32) -> anyhow::Result<()> {
        for index in self.cuantas(change)..n {
            let coin = self.params.bip44_coin_type;
            let path = if change {
                WalletPath::change(coin, self.account, index)?
            } else {
                WalletPath::receive(coin, self.account, index)?
            };
            let commitment = commitment(&self.llaves(&path)?);
            self.direcciones.push(Direccion {
                path,
                commitment,
                change,
                index,
            });
        }
        Ok(())
    }

    /// Direcciones derivadas.
    pub fn direcciones(&self) -> &[Direccion] {
        &self.direcciones
    }

    /// Dirección en texto (Bech32m con el HRP de la red).
    pub fn texto(&self, d: &Direccion) -> anyhow::Result<String> {
        address::encode(self.params.hrp, &d.commitment)
            .ok_or_else(|| anyhow::anyhow!("hrp inválido"))
    }

    fn compromisos(&self) -> Vec<Value> {
        self.direcciones
            .iter()
            .map(|d| json!(d.commitment.to_string()))
            .collect()
    }

    /// Prepara la firma de un QPSBT, **sin red**: ubica la dirección de cada entrada (por la
    /// ruta que trae o derivando hasta `buscar` direcciones por rama) y calcula tarifa y
    /// tamaño. Todavía no firma nada.
    pub fn preparar_qpsbt(&mut self, q: Qpsbt, buscar: u32) -> anyhow::Result<FirmaQpsbt> {
        if q.magic != self.params.magic {
            anyhow::bail!("el QPSBT es de otra red");
        }
        q.check()?;
        // Las extensiones no se muestran antes de firmar: con la versión 2 ya estándar
        // (compromiso L2, QIP-0003), un nodo vigilante podría colar una. Solo versión 1.
        if q.tx.version != 1 || !q.tx.extensions.is_empty() {
            anyhow::bail!(
                "el QPSBT trae una tx de versión {} con {} extensiones: solo se firman tx de \
                 versión 1 sin extensiones",
                q.tx.version,
                q.tx.extensions.len()
            );
        }
        let mut rutas = Vec::new();
        for (n, d) in q.inputs.iter().enumerate() {
            let ruta = match d.path {
                Some((cuenta, rama, indice)) => {
                    if cuenta != self.account {
                        anyhow::bail!(
                            "la entrada {n} es de la cuenta {cuenta}: use --cuenta {cuenta}"
                        );
                    }
                    let coin = self.params.bip44_coin_type;
                    let path = match rama {
                        0 => WalletPath::receive(coin, cuenta, indice)?,
                        1 => WalletPath::change(coin, cuenta, indice)?,
                        _ => anyhow::bail!("la entrada {n} trae una rama inválida ({rama})"),
                    };
                    if commitment(&self.llaves(&path)?) != d.commitment {
                        anyhow::bail!(
                            "la entrada {n} dice ser de la ruta {cuenta}/{rama}/{indice}, pero                              esa dirección no es la que gasta: no se firma"
                        );
                    }
                    path
                }
                None => self.buscar(&d.commitment, buscar)?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "la entrada {n} no es de esta cartera (se buscó en las primeras {buscar}                          direcciones de cada rama de la cuenta {}; vea --buscar y --cuenta)",
                        self.account
                    )
                })?,
            };
            rutas.push(ruta);
        }
        let propias = self.por_compromiso();
        let mut salidas = Vec::new();
        for o in &q.tx.outputs {
            let texto = address::encode(self.params.hrp, &o.commitment)
                .ok_or_else(|| anyhow::anyhow!("hrp inválido"))?;
            let propia = propias.get(&o.commitment).map(|d| d.change);
            salidas.push((texto, o.value.0, propia));
        }
        let vsize = q.vsize_firmada(&vec![quantic_wallet::qpsbt::HOJA_A_BYTES; q.inputs.len()]);
        let tarifa = q
            .fee()
            .ok_or_else(|| anyhow::anyhow!("las salidas suman más que las entradas"))?;
        Ok(FirmaQpsbt {
            entradas: q.total_in().unwrap_or(0),
            tasa: tarifa / (vsize as u64).max(1),
            tarifa,
            vsize: vsize as u64,
            salidas,
            rutas,
            q,
        })
    }

    /// Firma lo preparado. Comprueba que el tamaño sea el previsto.
    pub fn firmar_qpsbt(&self, f: &FirmaQpsbt) -> anyhow::Result<Transaction> {
        let mut tx = f.q.tx.clone();
        for (n, ruta) in f.rutas.iter().enumerate() {
            f.q.firmar_entrada(&mut tx, n, &self.llaves(ruta)?)?;
        }
        if tx.vsize() as u64 != f.vsize {
            anyhow::bail!(
                "la tx firmada mide {} vB y se anunciaron {}: no se entrega",
                tx.vsize(),
                f.vsize
            );
        }
        Ok(tx)
    }

    /// Busca `c` entre las direcciones de la cuenta, derivando de a [`GAP`] por rama hasta
    /// `hasta`.
    fn buscar(&mut self, c: &Hash48, hasta: u32) -> anyhow::Result<Option<WalletPath>> {
        loop {
            if let Some(d) = self.direcciones.iter().find(|d| d.commitment == *c) {
                return Ok(Some(d.path));
            }
            let ya = self.cuantas(false).min(self.cuantas(true));
            if ya >= hasta {
                return Ok(None);
            }
            let n = ya.saturating_add(GAP).min(hasta);
            self.derivar(false, n)?;
            self.derivar(true, n)?;
        }
    }

    fn por_compromiso(&self) -> HashMap<Hash48, &Direccion> {
        self.direcciones.iter().map(|d| (d.commitment, d)).collect()
    }

    /// Historial y compromisos usados. Extiende las ramas hasta tener [`GAP`] direcciones sin
    /// usar después de la última usada.
    pub async fn historial(
        &mut self,
        rpc: &impl Nodo,
    ) -> anyhow::Result<(Vec<Movimiento>, HashSet<Hash48>)> {
        loop {
            let r = rpc
                .call("scanhistory", vec![json!(self.compromisos())])
                .await?;
            let used: HashSet<Hash48> = r["used"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("scanhistory sin `used`"))?
                .iter()
                .map(hex48)
                .collect::<anyhow::Result<_>>()?;
            let mut extendio = false;
            for change in [false, true] {
                let ultima = self
                    .direcciones
                    .iter()
                    .filter(|d| d.change == change && used.contains(&d.commitment))
                    .map(|d| d.index + 1)
                    .max()
                    .unwrap_or(0);
                if ultima + GAP > self.cuantas(change) {
                    self.derivar(change, ultima + GAP)?;
                    extendio = true;
                }
            }
            if extendio {
                continue;
            }
            let movs = r["transactions"]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("scanhistory sin `transactions`"))?
                .iter()
                .map(|t| {
                    Ok(Movimiento {
                        txid: t["txid"].as_str().unwrap_or_default().to_string(),
                        height: t["height"].as_u64(),
                        confirmations: t["confirmations"].as_u64().unwrap_or(0),
                        coinbase: t["coinbase"].as_bool().unwrap_or(false),
                        received: num(&t["received"])?,
                        sent: num(&t["sent"])?,
                    })
                })
                .collect::<anyhow::Result<_>>()?;
            return Ok((movs, used));
        }
    }

    /// Monedas de la cartera (confirmadas y en la mempool). Llamar antes a [`Self::historial`]
    /// para que las ramas cubran todas las direcciones usadas.
    pub async fn monedas(&self, rpc: &impl Nodo) -> anyhow::Result<Vec<Moneda>> {
        let r = rpc
            .call("scanutxos", vec![json!(self.compromisos())])
            .await?;
        let mut out = Vec::new();
        for (key, confirmed) in [("confirmed", true), ("unconfirmed", false)] {
            for m in r[key]
                .as_array()
                .ok_or_else(|| anyhow::anyhow!("scanutxos sin `{key}`"))?
            {
                out.push(Moneda {
                    outpoint: OutPoint {
                        txid: hex48(&m["txid"])?,
                        vout: u32::try_from(num(&m["vout"])?)?,
                    },
                    value: num(&m["value"])?,
                    commitment: hex48(&m["commitment"])?,
                    height: if confirmed {
                        Some(num(&m["height"])?)
                    } else {
                        None
                    },
                    confirmations: m["confirmations"].as_u64().unwrap_or(0),
                    coinbase: m["coinbase"].as_bool().unwrap_or(false),
                    mature: if confirmed {
                        m["mature"].as_bool().unwrap_or(false)
                    } else {
                        false
                    },
                    spent_in_mempool: m["spent_in_mempool"].as_bool().unwrap_or(true),
                });
            }
        }
        let mias: HashSet<Hash48> = self.direcciones.iter().map(|d| d.commitment).collect();
        if out.iter().any(|m| !mias.contains(&m.commitment)) {
            anyhow::bail!("el nodo devolvió monedas que no son de esta cartera");
        }
        Ok(out)
    }

    /// Tasa mínima que acepta la mempool ahora: tarifa base del próximo bloque + propina mínima.
    pub async fn tasa_minima(rpc: &impl Nodo) -> anyhow::Result<u64> {
        let info = rpc.call("getblockchaininfo", vec![]).await?;
        let base = num(&info["base_fee"])?;
        let mp = rpc.call("getmempoolinfo", vec![]).await?;
        let propina = mp["min_tip_rate"]
            .as_u64()
            .unwrap_or(PROPINA_MINIMA)
            .max(PROPINA_MINIMA);
        Ok(base.saturating_add(propina))
    }

    /// Tasa de un envío (quanta/vB): la pedida, que no puede ser menor que la mínima de ahora;
    /// sin pedir, la de `estimatefee 6` o, sin datos, la mínima.
    pub async fn tasa(rpc: &impl Nodo, pedida: Option<u64>) -> anyhow::Result<u64> {
        let minima = Self::tasa_minima(rpc).await?;
        Ok(match pedida {
            Some(t) if t < minima => anyhow::bail!(
                "--tarifa {t} quanta/vB es menor que la mínima de ahora ({minima}: base del \
                 próximo bloque + propina mínima)"
            ),
            Some(t) => t,
            None => match rpc.call("estimatefee", vec![json!(6)]).await {
                Ok(e) => e["fee_rate"].as_u64().unwrap_or(minima).max(minima),
                Err(_) => minima,
            },
        })
    }

    /// Arma y firma el envío de `monto` quanta a `destino`. `tasa`: quanta por vbyte en total
    /// (base + propina); si falta, la de `estimatefee 6` o, sin datos, la mínima. Nunca menos
    /// que la mínima. No envía nada.
    pub async fn preparar_envio(
        &mut self,
        rpc: &impl Nodo,
        destino: &str,
        monto: u64,
        tasa: Option<u64>,
    ) -> anyhow::Result<Envio> {
        self.preparar_envio_varios(rpc, &[(destino.to_string(), monto)], tasa)
            .await
    }

    /// Como [`Self::preparar_envio`], a varios destinos en una sola tx (hasta
    /// [`MAX_DESTINOS`]), en el orden dado; el cambio va al final.
    pub async fn preparar_envio_varios(
        &mut self,
        rpc: &impl Nodo,
        destinos: &[(String, u64)],
        tasa: Option<u64>,
    ) -> anyhow::Result<Envio> {
        self.preparar(rpc, destinos, tasa, None).await
    }

    /// Como [`Self::preparar_envio_varios`], y además publica `raiz` (32 B, el hash del
    /// encabezado de un lote de la L2) como compromiso L2: la tx sale en versión 2 con una sola
    /// extensión 0x0002 (QIP-0003), la única forma con extensiones que la mempool retransmite.
    /// La extensión va firmada y paga su tarifa completa (36 vB más).
    pub async fn preparar_envio_con_compromiso_l2(
        &mut self,
        rpc: &impl Nodo,
        destinos: &[(String, u64)],
        raiz: [u8; 32],
        tasa: Option<u64>,
    ) -> anyhow::Result<Envio> {
        self.preparar(rpc, destinos, tasa, Some(raiz)).await
    }

    async fn preparar(
        &mut self,
        rpc: &impl Nodo,
        destinos: &[(String, u64)],
        tasa: Option<u64>,
        compromiso_l2: Option<[u8; 32]>,
    ) -> anyhow::Result<Envio> {
        if destinos.is_empty() || destinos.len() > MAX_DESTINOS {
            anyhow::bail!("entre 1 y {MAX_DESTINOS} destinos");
        }
        let mut dests: Vec<(Hash48, u64)> = Vec::new();
        for (d, m) in destinos {
            if *m == 0 || *m > Amount::MAX_MONEY.0 {
                anyhow::bail!("monto fuera de rango para {d}");
            }
            dests.push((decodificar_destino(&self.params, d)?, *m));
        }
        let monto = dests
            .iter()
            .try_fold(0u64, |a, (_, m)| a.checked_add(*m))
            .filter(|t| *t <= Amount::MAX_MONEY.0)
            .ok_or_else(|| anyhow::anyhow!("la suma de los montos está fuera de rango"))?;
        let destino = match destinos {
            [(d, _)] => d.clone(),
            v => format!("{} destinos", v.len()),
        };
        let (_, used) = self.historial(rpc).await?;
        let tasa = Self::tasa(rpc, tasa).await?;
        let mut gastables: Vec<Moneda> = self
            .monedas(rpc)
            .await?
            .into_iter()
            .filter(|m| m.height.is_some() && m.mature && !m.spent_in_mempool)
            .collect();
        gastables.sort_by(|a, b| {
            b.value
                .cmp(&a.value)
                .then(a.outpoint.txid.cmp(&b.outpoint.txid))
        });
        let disponible: u64 = gastables.iter().map(|m| m.value).sum();
        if disponible < monto {
            anyhow::bail!(
                "saldo gastable insuficiente: {} QTIC disponibles, se piden {}",
                crate::monto::format_qtic(disponible),
                crate::monto::format_qtic(monto)
            );
        }
        let cambio_dir = self
            .direcciones
            .iter()
            .filter(|d| d.change && !used.contains(&d.commitment))
            .min_by_key(|d| d.index)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("sin dirección de cambio libre"))?;
        for k in 1..=gastables.len() {
            let entradas = &gastables[..k];
            let total: u64 = entradas.iter().map(|m| m.value).sum();
            // Con cambio.
            let con = |cambio: u64| {
                let mut v = dests.clone();
                v.push((cambio_dir.commitment, cambio));
                v
            };
            let vs2 = self.firmar(entradas, &con(1), compromiso_l2)?.vsize() as u64;
            if vs2 > MAX_VSIZE {
                anyhow::bail!("harían falta demasiadas entradas (más de {MAX_VSIZE} vbytes)");
            }
            let tarifa2 = vs2.saturating_mul(tasa);
            if let Some(cambio) = total
                .checked_sub(monto)
                .and_then(|x| x.checked_sub(tarifa2))
                .filter(|c| *c >= CAMBIO_MINIMO)
            {
                let tx = self.firmar(entradas, &con(cambio), compromiso_l2)?;
                return Ok(Envio {
                    vsize: tx.vsize() as u64,
                    tx,
                    destino: destino.clone(),
                    monto,
                    destinos: destinos.to_vec(),
                    tarifa: tarifa2,
                    tasa,
                    cambio,
                    direccion_cambio: Some(self.texto(&cambio_dir)?),
                    entradas: k,
                    compromiso_l2,
                });
            }
            // Sin cambio: lo que sobra (menos que el mínimo de cambio) va a la tarifa.
            let vs1 = self.firmar(entradas, &dests, compromiso_l2)?.vsize() as u64;
            if vs1 <= MAX_VSIZE && total >= monto.saturating_add(vs1.saturating_mul(tasa)) {
                let tx = self.firmar(entradas, &dests, compromiso_l2)?;
                return Ok(Envio {
                    vsize: tx.vsize() as u64,
                    tx,
                    destino: destino.clone(),
                    monto,
                    destinos: destinos.to_vec(),
                    tarifa: total - monto,
                    tasa,
                    cambio: 0,
                    direccion_cambio: None,
                    entradas: k,
                    compromiso_l2,
                });
            }
        }
        anyhow::bail!(
            "saldo gastable insuficiente para el monto más la tarifa ({} QTIC disponibles)",
            crate::monto::format_qtic(disponible)
        )
    }

    /// Arma la tx que gasta `entradas` hacia `salidas` y firma cada entrada con la hoja A
    /// (Schnorr + ML-DSA-87) de su dirección. Con `compromiso_l2`, versión 2 y la extensión
    /// 0x0002 (la firma la cubre: sighash `QTC-SH-EXT-v1`); si no, versión 1 sin extensiones.
    fn firmar(
        &self,
        entradas: &[Moneda],
        salidas: &[(Hash48, u64)],
        compromiso_l2: Option<[u8; 32]>,
    ) -> anyhow::Result<Transaction> {
        let (version, extensions) = match compromiso_l2 {
            Some(raiz) => (2, vec![Extension::compromiso_l2(raiz)]),
            None => (1, Vec::new()),
        };
        let mut tx = Transaction {
            version,
            inputs: entradas
                .iter()
                .map(|m| TxIn {
                    prevout: m.outpoint,
                    sequence: u32::MAX,
                    witness: Witness::default(),
                })
                .collect(),
            outputs: salidas
                .iter()
                .map(|(c, v)| TxOut::pay(Amount(*v), *c))
                .collect(),
            lock_time: 0,
            extensions,
        };
        let spent: Vec<TxOut> = entradas
            .iter()
            .map(|m| TxOut::pay(Amount(m.value), m.commitment))
            .collect();
        let dirs = self.por_compromiso();
        for (i, m) in entradas.iter().enumerate() {
            let d = dirs.get(&m.commitment).ok_or_else(|| {
                anyhow::anyhow!("moneda de una dirección que no es de la cartera")
            })?;
            let k = self.llaves(&d.path)?;
            sign_input(&mut tx, i, &spent, &k)
                .map_err(|e| anyhow::anyhow!("no se pudo firmar la entrada {i}: {e}"))?;
        }
        Ok(tx)
    }
}

/// Tope de tarifa por vbyte que `firmar` acepta sin `--tarifa-maxima` (quanta/vB): 1000 veces
/// la mínima. Una tarifa así casi siempre es un error (o un QPSBT armado para quemar fondos).
pub const TASA_MAXIMA_POR_DEFECTO: u64 = 1_000;

/// Un QPSBT listo para firmar, con lo que hay que mostrar antes.
pub struct FirmaQpsbt {
    /// El QPSBT (ya comprobado).
    pub q: Qpsbt,
    /// Ruta de cada entrada.
    pub rutas: Vec<WalletPath>,
    /// Suma de entradas (quanta).
    pub entradas: u64,
    /// Salidas: dirección, monto y, si es de la cartera, si es de cambio.
    pub salidas: Vec<(String, u64, Option<bool>)>,
    /// Tarifa total (quanta).
    pub tarifa: u64,
    /// Tamaño de la tx firmada (vbytes).
    pub vsize: u64,
    /// Tarifa por vbyte.
    pub tasa: u64,
}

impl FirmaQpsbt {
    /// Se niega a firmar algo fuera de política: más de [`MAX_VSIZE`] vbytes o una tarifa por
    /// vbyte por encima de `tasa_maxima`.
    pub fn comprobar(&self, tasa_maxima: u64) -> anyhow::Result<()> {
        if self.vsize > MAX_VSIZE {
            anyhow::bail!(
                "la tx firmada mediría {} vbytes, más que el tope de {MAX_VSIZE}: la mempool no                  la aceptaría",
                self.vsize
            );
        }
        if self.tasa > tasa_maxima {
            anyhow::bail!(
                "tarifa de {} quanta/vB ({} QTIC en total), más que el tope de {tasa_maxima}: no                  se firma (si es a propósito, suba --tarifa-maxima)",
                self.tasa,
                crate::monto::format_qtic(self.tarifa)
            );
        }
        Ok(())
    }
}

/// Envía una tx firmada. Devuelve el txid.
pub async fn enviar(rpc: &impl Nodo, envio: &Envio) -> anyhow::Result<String> {
    let hex = hex::encode(envio.tx.to_bytes());
    let r = rpc.call("sendrawtransaction", vec![json!(hex)]).await?;
    let txid = ids::txid(&envio.tx).to_string();
    match r.as_str() {
        Some(t) if t == txid => Ok(txid),
        _ => anyhow::bail!("el nodo respondió otro txid: {r}"),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {

    #[test]
    fn destinos_de_a_y_csv() {
        let a = vec!["rqt1x=1.5".to_string(), " rqt1y = 0.00000001 ".to_string()];
        let csv = "direccion,monto\n# comentario\n\nrqt1z,2\nrqt1w, 0.1\n";
        let d = leer_destinos(&a, Some(csv)).unwrap();
        assert_eq!(
            d,
            vec![
                ("rqt1x".to_string(), 150_000_000),
                ("rqt1y".to_string(), 1),
                ("rqt1z".to_string(), 200_000_000),
                ("rqt1w".to_string(), 10_000_000),
            ]
        );
        for mal in ["rqt1x", "rqt1x=", "rqt1x=1.000000001", "rqt1x=-1"] {
            assert!(leer_destinos(&[mal.to_string()], None).is_err(), "{mal}");
        }
        let e = leer_destinos(&[], Some("rqt1z,2\nrqt1w;3\n")).unwrap_err();
        assert!(e.to_string().contains("línea 2"), "{e}");
        let mucho: String = (0..=MAX_DESTINOS).map(|i| format!("d{i},1\n")).collect();
        assert!(leer_destinos(&[], Some(&mucho)).is_err());
    }

    #[test]
    fn estados_de_address() {
        assert_eq!(
            estado_direccion(Some(true)),
            "YA RECIBIÓ FONDOS: no la reutilice"
        );
        assert_eq!(estado_direccion(Some(false)), "sin usar");
        assert_eq!(estado_direccion(None), "sin consultar");
    }

    use super::*;

    fn moneda(value: u64, height: Option<u64>, mature: bool, spent: bool) -> Moneda {
        Moneda {
            outpoint: OutPoint {
                txid: Hash48([value as u8; 48]),
                vout: 0,
            },
            value,
            commitment: Hash48::ZERO,
            height,
            confirmations: 0,
            coinbase: !mature,
            mature,
            spent_in_mempool: spent,
        }
    }

    #[test]
    fn saldo_confirmado_inmaduro_y_sin_confirmar() {
        let s = saldo(&[
            moneda(100, Some(1), true, false),
            moneda(50, Some(2), false, false),
            moneda(30, Some(3), true, true),
            moneda(20, None, false, false),
            moneda(5, None, false, true),
        ]);
        assert_eq!(
            s,
            Saldo {
                confirmado: 100,
                inmaduro: 50,
                sin_confirmar: 20 - 30,
            }
        );
    }

    /// Lo que imprime `listar-utxo`, exacto: una línea por moneda (sin espacios al final si no
    /// hay notas), las notas de cada caso y el total con lo gastable ahora.
    #[test]
    fn listar_utxo_imprime_cada_moneda_y_el_total() {
        assert_eq!(listar_monedas(&[]), "(sin monedas)\n");
        let t = |b: u8| Hash48([b; 48]).to_string();
        let mut normal = moneda(150_000_000, Some(10), true, false);
        normal.coinbase = false;
        normal.confirmations = 3;
        normal.outpoint.vout = 1;
        let mut cb_madura = moneda(600_000_000, Some(2), true, false);
        cb_madura.coinbase = true;
        cb_madura.confirmations = 120;
        let mut cb_inmadura = moneda(600_000_000, Some(90), false, false);
        cb_inmadura.confirmations = 12;
        let mut gastada = moneda(1, Some(5), true, true);
        gastada.coinbase = false;
        gastada.confirmations = 7;
        let mut entrante = moneda(2_500, None, false, false);
        entrante.coinbase = false;
        entrante.mature = true;
        let ms = [normal, cb_madura, cb_inmadura, gastada, entrante];
        let esperado = format!(
            "{}:1  1.50000000 QTIC  3 conf.\n\
             {}:0  6.00000000 QTIC  120 conf.  coinbase\n\
             {}:0  6.00000000 QTIC  12 conf.  coinbase, inmadura\n\
             {}:0  0.00000001 QTIC  7 conf.  gastada en la mempool\n\
             {}:0  0.00002500 QTIC  0 conf.  sin confirmar\n\
             total: 13.50002501 QTIC en 5 monedas; gastable ahora: 7.50000000 QTIC\n",
            t(0x80),
            t(0),
            t(0),
            t(1),
            t(0xc4)
        );
        assert_eq!(listar_monedas(&ms), esperado);
        // Una sola: «moneda» en singular. Nada de espacios al final de una línea.
        let una = listar_monedas(&ms[..1]);
        assert!(
            una.ends_with("en 1 moneda; gastable ahora: 1.50000000 QTIC\n"),
            "{una}"
        );
        assert!(listar_monedas(&ms).lines().all(|l| l == l.trim_end()));
        // JSON: los mismos datos, campo por campo.
        let j = listar_monedas_json(&ms);
        assert_eq!(j.as_array().unwrap().len(), 5);
        assert_eq!(
            j[2],
            json!({
                "txid": t(0), "vout": 0, "value": 600_000_000u64, "height": 90,
                "confirmations": 12, "coinbase": true, "mature": false,
                "spent_in_mempool": false,
            })
        );
        assert_eq!(j[4]["height"], Value::Null);
    }

    #[test]
    fn destino_de_otra_red_se_rechaza() {
        let main = ChainParams::mainnet();
        let reg = ChainParams::regtest();
        let c = Hash48([7; 48]);
        let a_reg = address::encode(reg.hrp, &c).unwrap();
        let a_main = address::encode(main.hrp, &c).unwrap();
        assert_eq!(decodificar_destino(&reg, &a_reg).unwrap(), c);
        let e = decodificar_destino(&main, &a_reg).unwrap_err().to_string();
        assert!(e.contains("es de regtest"), "{e}");
        let e = decodificar_destino(&reg, &a_main).unwrap_err().to_string();
        assert!(e.contains("es de mainnet"), "{e}");
        assert!(decodificar_destino(&reg, "rqt1noesunadireccion").is_err());
        // Un carácter cambiado rompe la suma de control de Bech32m.
        let mut mal = a_reg.into_bytes();
        let last = mal.len() - 1;
        mal[last] = if mal[last] == b'q' { b'p' } else { b'q' };
        assert!(decodificar_destino(&reg, &String::from_utf8(mal).unwrap()).is_err());
    }

    /// Las direcciones de la cartera son las de `address` (misma ruta y hoja de recuperación),
    /// sin repetirse entre recepción y cambio.
    #[test]
    fn direcciones_derivadas() {
        let frase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                     abandon abandon abandon abandon abandon art";
        let p = ChainParams::regtest();
        let c = Cartera::new(p.clone(), frase, "", 0).unwrap();
        assert_eq!(c.direcciones().len(), 2 * GAP as usize);
        let w = Wallet::from_mnemonic(frase, "").unwrap();
        let k = w
            .keys(
                &WalletPath::receive(p.bip44_coin_type, 0, 3).unwrap(),
                p.recovery_params,
            )
            .unwrap();
        let d = c
            .direcciones()
            .iter()
            .find(|d| !d.change && d.index == 3)
            .unwrap();
        assert_eq!(d.commitment, commitment(&k));
        let todas: HashSet<Hash48> = c.direcciones().iter().map(|d| d.commitment).collect();
        assert_eq!(todas.len(), 2 * GAP as usize);
        assert!(c.texto(d).unwrap().starts_with("rqt1"));
        assert!(Cartera::new(p.clone(), "una frase que no es", "", 0).is_err());
        // Con contraseña BIP-39, otra cartera: la de `Wallet::from_mnemonic(frase, contraseña)`.
        let c2 = Cartera::new(p.clone(), frase, "TREZOR", 0).unwrap();
        let k2 = Wallet::from_mnemonic(frase, "TREZOR")
            .unwrap()
            .keys(
                &WalletPath::receive(p.bip44_coin_type, 0, 0).unwrap(),
                p.recovery_params,
            )
            .unwrap();
        assert_eq!(c2.direcciones()[0].commitment, commitment(&k2));
        assert!(!todas.contains(&c2.direcciones()[0].commitment));
    }
}
