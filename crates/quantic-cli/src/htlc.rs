//! HTLC para intercambios atómicos QTIC↔BTC (ver `docs/intercambio-btc.md`).
//!
//! Una salida con dos hojas de política (0x03): **cobro** `{ receptor Y hashlock SHA-256(H) }` y
//! **reembolso** `{ emisor Y after(vence) }`. Las dos partes se identifican por el hash de su
//! llave de política (`policy_key_hash`, 48 bytes): nadie comparte llaves públicas enteras ni
//! secretos. El consenso exige una preimagen de exactamente 32 bytes, así que del lado de
//! Quantic no hace falta el `OP_SIZE 32 OP_EQUALVERIFY` que sí hace falta en Bitcoin.
//!
//! Todo lo de este módulo funciona sin red; los comandos de `main.rs` consultan al nodo.

use quantic_consensus::ChainParams;
use quantic_crypto::{hash, hybrid};
use quantic_primitives::{
    Amount, Decodable, Encodable, Hash48, OutPoint, Transaction, TxIn, TxOut, Witness,
};
use quantic_script::{
    Leaf,
    leaf::{HashKind, PolicyLeaf, policy_key_hash},
    verify::LOCKTIME_THRESHOLD,
};
use quantic_wallet::{AccountKeys, Wallet, WalletPath, address, policy};
use serde_json::{Value, json};

use crate::rpc::Rpc;

/// Marca y versión del archivo de un HTLC.
pub const MARCA: &str = "quantic_htlc";
/// Vencimiento mínimo recomendado desde ahora, en bloques (24 h con bloques de 2 min). Por
/// debajo, `htlc crear` avisa; por debajo de `max_reorg_depth + 1`, se niega.
pub const VENCE_RECOMENDADO: u64 = 720;
/// Lo que queda de una salida después de la tarifa no puede ser menos que esto (quanta).
pub const MINIMO_SALIDA: u64 = 1_000;
/// `sequence` de las entradas de reembolso: no final (habilita el `lock_time`) y sin bloqueo
/// relativo (bit 31).
pub const SEQUENCE_REEMBOLSO: u32 = 0xFFFF_FFFE;

/// Un HTLC: quién cobra con la preimagen, quién se reembolsa después de `vence` (altura).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Htlc {
    /// SHA-256 de la preimagen (32 bytes): el mismo `H` en las dos cadenas.
    pub hash: [u8; 32],
    /// Altura desde la que vale el reembolso (`after`, absoluto).
    pub vence: u32,
    /// Hash de la llave de política de quien cobra.
    pub receptor: Hash48,
    /// Hash de la llave de política de quien se reembolsa.
    pub emisor: Hash48,
}

/// Qué rama se gasta.
pub enum Rama {
    /// Cobro con la preimagen.
    Cobro([u8; 32]),
    /// Reembolso después de `vence`.
    Reembolso,
}

/// Llaves de la cartera en la cuenta `cuenta`, rama `rama_cambio`, índice `indice`: las del
/// HTLC (con la hoja de recuperación de la red, como `address`).
pub fn llave_de_cartera(
    w: &Wallet,
    p: &ChainParams,
    cuenta: u32,
    rama_cambio: bool,
    indice: u32,
) -> anyhow::Result<AccountKeys> {
    let coin = p.bip44_coin_type;
    let path = if rama_cambio {
        WalletPath::change(coin, cuenta, indice)?
    } else {
        WalletPath::receive(coin, cuenta, indice)?
    };
    Ok(w.keys(&path, p.recovery_params)?)
}

/// Hash de la llave de política de `pk`, en hex: lo que una parte le pasa a la otra.
pub fn llave(pk: &hybrid::PublicKey) -> String {
    policy_key_hash(pk).to_string()
}

fn hex32(s: &str, que: &str) -> anyhow::Result<[u8; 32]> {
    hex::decode(s.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| anyhow::anyhow!("{que}: se esperan 64 caracteres hex"))
}

fn hex48(s: &str, que: &str) -> anyhow::Result<Hash48> {
    hex::decode(s.trim())
        .ok()
        .and_then(|b| Hash48::from_slice(&b))
        .ok_or_else(|| anyhow::anyhow!("{que}: se esperan 96 caracteres hex"))
}

/// Lee una preimagen (64 caracteres hex).
pub fn preimagen(s: &str) -> anyhow::Result<[u8; 32]> {
    hex32(s, "preimagen")
}

impl Htlc {
    /// Desde los textos de la línea de comandos. Rechaza un vencimiento por tiempo (solo
    /// alturas) y receptor igual a emisor.
    pub fn new(hash: &str, vence: u64, receptor: &str, emisor: &str) -> anyhow::Result<Self> {
        let vence = u32::try_from(vence)
            .ok()
            .filter(|v| *v > 0 && *v < LOCKTIME_THRESHOLD)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "--vence es una altura de bloque (1 a {})",
                    LOCKTIME_THRESHOLD - 1
                )
            })?;
        let h = Self {
            hash: hex32(hash, "--hash (SHA-256 de la preimagen)")?,
            vence,
            receptor: hex48(receptor, "--receptor")?,
            emisor: hex48(emisor, "--emisor")?,
        };
        if h.receptor == h.emisor {
            anyhow::bail!("receptor y emisor tienen la misma llave");
        }
        h.hojas()?;
        Ok(h)
    }

    /// Hojas (cobro, reembolso).
    pub fn hojas(&self) -> anyhow::Result<(PolicyLeaf, PolicyLeaf)> {
        let cobro = PolicyLeaf {
            k: 1,
            keys: vec![self.receptor],
            after: None,
            older: None,
            hashlock: Some((HashKind::Sha256, self.hash)),
        };
        let reembolso = PolicyLeaf {
            k: 1,
            keys: vec![self.emisor],
            after: Some(self.vence),
            older: None,
            hashlock: None,
        };
        if !cobro.is_valid() || !reembolso.is_valid() {
            anyhow::bail!("hojas del HTLC inválidas");
        }
        Ok((cobro, reembolso))
    }

    /// Compromiso de la salida (raíz del árbol de dos hojas).
    pub fn compromiso(&self) -> anyhow::Result<Hash48> {
        let (c, r) = self.hojas()?;
        Ok(policy::tree2(&c, &r).0)
    }

    /// Dirección de la salida en la red `p`.
    pub fn direccion(&self, p: &ChainParams) -> anyhow::Result<String> {
        address::encode(p.hrp, &self.compromiso()?).ok_or_else(|| anyhow::anyhow!("hrp inválido"))
    }

    /// Archivo JSON del HTLC: lo que las dos partes guardan y comparan.
    pub fn to_json(&self, p: &ChainParams) -> anyhow::Result<Value> {
        Ok(json!({
            MARCA: 1,
            "network": p.network.name(),
            "hash_sha256": hex::encode(self.hash),
            "vence": self.vence,
            "receptor": self.receptor.to_string(),
            "emisor": self.emisor.to_string(),
            "address": self.direccion(p)?,
            "commitment": self.compromiso()?.to_string(),
        }))
    }

    /// Lee el archivo de [`Self::to_json`] y comprueba la red y que la dirección y el
    /// compromiso salgan de los datos (un archivo editado a mano no pasa).
    pub fn from_json(p: &ChainParams, v: &Value) -> anyhow::Result<Self> {
        if v[MARCA] != json!(1) {
            anyhow::bail!("no es un archivo de HTLC ({MARCA}: 1)");
        }
        let red = v["network"].as_str().unwrap_or("");
        if red != p.network.name() {
            anyhow::bail!("el HTLC es de la red {red}, no de {}", p.network.name());
        }
        let s = |k: &str| {
            v[k].as_str()
                .ok_or_else(|| anyhow::anyhow!("falta «{k}» en el archivo del HTLC"))
        };
        let h = Self::new(
            s("hash_sha256")?,
            v["vence"]
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("falta «vence»"))?,
            s("receptor")?,
            s("emisor")?,
        )?;
        if s("address")? != h.direccion(p)? || s("commitment")? != h.compromiso()?.to_string() {
            anyhow::bail!("la dirección del archivo no corresponde a sus datos: no se usa");
        }
        Ok(h)
    }

    /// Tx que gasta la salida `prevout` (de `valor` quanta) del HTLC por la rama `rama`, a
    /// `destino`, pagando `tasa` quanta/vB, firmada con `llave` (que tiene que ser la de la
    /// rama). El reembolso lleva `lock_time = vence`.
    #[allow(clippy::too_many_arguments)]
    pub fn gastar(
        &self,
        rama: &Rama,
        prevout: OutPoint,
        valor: u64,
        destino: Hash48,
        tasa: u64,
        llave: &hybrid::SecretKey,
    ) -> anyhow::Result<Transaction> {
        let (cobro, reembolso) = self.hojas()?;
        let (raiz, p_cobro, p_reembolso) = policy::tree2(&cobro, &reembolso);
        let (hoja, prueba, pre, quien, lock_time, sequence) = match rama {
            Rama::Cobro(pre) => {
                if hash::sha256(pre) != self.hash {
                    anyhow::bail!("la preimagen no corresponde al hash del HTLC");
                }
                (&cobro, p_cobro, Some(*pre), self.receptor, 0, u32::MAX)
            }
            Rama::Reembolso => (
                &reembolso,
                p_reembolso,
                None,
                self.emisor,
                self.vence,
                SEQUENCE_REEMBOLSO,
            ),
        };
        if policy_key_hash(&llave.public()) != quien {
            anyhow::bail!(
                "la llave de esta cartera no es la del {} del HTLC (revise --indice, \
                 --rama-cambio y --cuenta)",
                if pre.is_some() { "receptor" } else { "emisor" }
            );
        }
        let gastada = [TxOut::pay(Amount(valor), raiz)];
        let armar = |tarifa: u64| -> anyhow::Result<Transaction> {
            let neto = valor
                .checked_sub(tarifa)
                .filter(|n| *n >= MINIMO_SALIDA)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "la salida del HTLC ({valor} quanta) no alcanza para la tarifa \
                         ({tarifa} quanta) y una salida de al menos {MINIMO_SALIDA}"
                    )
                })?;
            let mut tx = Transaction {
                version: 1,
                inputs: vec![TxIn {
                    prevout,
                    sequence,
                    witness: Witness::default(),
                }],
                outputs: vec![TxOut::pay(Amount(neto), destino)],
                lock_time,
                extensions: Vec::new(),
            };
            let firma = policy::sign_part(&tx, 0, &gastada, hoja, llave)?;
            tx.inputs[0].witness = policy::combine(hoja, &prueba, pre, &[(0, firma)])
                .ok_or_else(|| anyhow::anyhow!("no se pudo armar el testigo"))?;
            Ok(tx)
        };
        // El tamaño no depende de la tarifa (firmas de largo fijo): se mide con tarifa 0.
        let vsize = armar(0)?.vsize() as u64;
        armar(vsize.saturating_mul(tasa))
    }

    /// Preimagen publicada por una tx que cobró este HTLC (la que el otro necesita para cobrar
    /// en la otra cadena). `None` si `tx` no gasta este HTLC por la rama de cobro.
    pub fn extraer_preimagen(&self, tx: &Transaction) -> anyhow::Result<Option<[u8; 32]>> {
        let hoja = Leaf::Policy(self.hojas()?.0).encode();
        for i in &tx.inputs {
            let w = &i.witness.0;
            if w.first() == Some(&hoja)
                && let Some(Ok(pre)) = w.get(2).map(|p| <[u8; 32]>::try_from(p.as_slice()))
                && hash::sha256(&pre) == self.hash
            {
                return Ok(Some(pre));
            }
        }
        Ok(None)
    }
}

// ------------------------------------------------------------------------ con el nodo

/// Altura de la punta del nodo.
pub async fn punta(rpc: &Rpc) -> anyhow::Result<u64> {
    rpc.call("getblockchaininfo", vec![]).await?["blocks"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("respuesta del nodo sin «blocks»"))
}

/// Comprueba un vencimiento contra la punta: error si no deja más de `max_reorg_depth` bloques
/// (una reorganización podría llevarse el depósito después del reembolso), aviso si deja menos
/// de [`VENCE_RECOMENDADO`].
pub fn comprobar_vence(p: &ChainParams, vence: u32, punta: u64) -> anyhow::Result<Option<String>> {
    let quedan = u64::from(vence).saturating_sub(punta);
    if quedan <= p.max_reorg_depth {
        anyhow::bail!(
            "--vence {vence} deja {quedan} bloques desde la punta ({punta}): tienen que ser más \
             de max_reorg_depth ({}); se recomiendan al menos {VENCE_RECOMENDADO} (24 h)",
            p.max_reorg_depth
        );
    }
    Ok((quedan < VENCE_RECOMENDADO).then(|| {
        format!(
            "aviso: --vence deja {quedan} bloques (unas {} h); se recomiendan al menos \
             {VENCE_RECOMENDADO} (24 h) y 24 h de diferencia con el vencimiento de Bitcoin \
             (docs/intercambio-btc.md)",
            quedan * p.target_spacing / 3600
        )
    }))
}

/// Lee `txid:n`.
pub fn outpoint(s: &str) -> anyhow::Result<OutPoint> {
    let (t, n) = s
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("--utxo: se espera txid:n"))?;
    Ok(OutPoint {
        txid: hex48(t, "--utxo (txid)")?,
        vout: n
            .parse()
            .map_err(|_| anyhow::anyhow!("--utxo: índice inválido «{n}»"))?,
    })
}

/// Un cobro o un reembolso listo para mostrar y enviar.
pub struct Gasto {
    /// La tx firmada.
    pub tx: Transaction,
    /// Valor de la salida del HTLC.
    pub valor: u64,
    /// Tarifa.
    pub tarifa: u64,
    /// Tasa (quanta/vB).
    pub tasa: u64,
    /// Dirección de destino.
    pub destino: String,
    /// Aviso para mostrar antes de confirmar.
    pub aviso: Option<String>,
}

/// Arma y firma el gasto del HTLC `h` en `utxo` por la rama `rama`, a `destino`, con la llave
/// `llave`. Comprueba con el nodo que la salida existe, no está gastada y es de este HTLC.
/// **Cobrar revela la preimagen:** se niega si la salida tiene menos de `max_reorg_depth + 1`
/// confirmaciones (una reorganización podría borrar el depósito con la preimagen ya pública).
/// El reembolso se niega antes de que valga (`punta ≥ vence`). No envía nada.
#[allow(clippy::too_many_arguments)]
pub async fn preparar(
    rpc: &Rpc,
    p: &ChainParams,
    h: &Htlc,
    rama: &Rama,
    utxo: OutPoint,
    destino: &str,
    tasa: Option<u64>,
    llave: &hybrid::SecretKey,
) -> anyhow::Result<Gasto> {
    let dest = crate::cartera::decodificar_destino(p, destino)?;
    let o = rpc
        .call(
            "gettxout",
            vec![json!(utxo.txid.to_string()), json!(utxo.vout), json!(true)],
        )
        .await?;
    if o.is_null() {
        anyhow::bail!(
            "{}:{} no está en el UTXO (no existe, no se confirmó o ya se gastó)",
            utxo.txid,
            utxo.vout
        );
    }
    if o["commitment"].as_str() != Some(&h.compromiso()?.to_string()) {
        anyhow::bail!("{}:{} no paga a este HTLC", utxo.txid, utxo.vout);
    }
    let valor = o["value"]
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("gettxout sin «value»"))?;
    let conf = o["confirmations"].as_u64().unwrap_or(0);
    let punta = punta(rpc).await?;
    let aviso = match rama {
        Rama::Cobro(_) => {
            let minimo = p.max_reorg_depth + 1;
            if conf < minimo {
                anyhow::bail!(
                    "la salida del HTLC tiene {conf} confirmaciones: cobrar publica la \
                     preimagen; espere a {minimo} (max_reorg_depth + 1)"
                );
            }
            (punta >= u64::from(h.vence)).then(|| {
                format!(
                    "aviso: el HTLC venció en la altura {} (punta {punta}): el emisor ya puede \
                     reembolsarse y gana el que entre primero en un bloque",
                    h.vence
                )
            })
        }
        Rama::Reembolso => {
            if punta < u64::from(h.vence) {
                anyhow::bail!(
                    "el reembolso vale desde que la punta llega a {} (faltan {} bloques, unas \
                     {} h)",
                    h.vence,
                    u64::from(h.vence) - punta,
                    (u64::from(h.vence) - punta) * p.target_spacing / 3600
                );
            }
            None
        }
    };
    let tasa = crate::cartera::Cartera::tasa(rpc, tasa).await?;
    let tx = h.gastar(rama, utxo, valor, dest, tasa, llave)?;
    Ok(Gasto {
        tarifa: valor - tx.outputs[0].value.0,
        tx,
        valor,
        tasa,
        destino: destino.to_string(),
        aviso,
    })
}

/// Envía el gasto; devuelve el txid.
pub async fn enviar(rpc: &Rpc, g: &Gasto) -> anyhow::Result<String> {
    let r = rpc
        .call(
            "sendrawtransaction",
            vec![json!(hex::encode(g.tx.to_bytes()))],
        )
        .await?;
    let txid = quantic_crypto::ids::txid(&g.tx).to_string();
    match r.as_str() {
        Some(t) if t == txid => Ok(txid),
        _ => anyhow::bail!("el nodo respondió otro txid: {r}"),
    }
}

/// Preimagen publicada por la tx `txid` (en la mempool, con `txindex`, o en el bloque
/// `bloque`), que cobró el HTLC `h`.
pub async fn extraer(
    rpc: &Rpc,
    h: &Htlc,
    txid: &str,
    bloque: Option<&str>,
) -> anyhow::Result<[u8; 32]> {
    let mut params = vec![json!(txid), json!(false)];
    if let Some(b) = bloque {
        params.push(json!(b));
    }
    let hx = rpc.call("getrawtransaction", params).await?;
    let tx = decodificar_tx(hx.as_str().unwrap_or(""))?;
    h.extraer_preimagen(&tx)?
        .ok_or_else(|| anyhow::anyhow!("la tx {txid} no cobra este HTLC con la preimagen"))
}

/// Tx desde hex.
pub fn decodificar_tx(hx: &str) -> anyhow::Result<Transaction> {
    let b = hex::decode(hx.trim()).map_err(|_| anyhow::anyhow!("tx: hex inválido"))?;
    Transaction::from_bytes(&b).map_err(|e| anyhow::anyhow!("tx mal formada: {e}"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use quantic_crypto::{mldsa, schnorr};
    use quantic_script::verify::{ScriptFlags, verify_input};

    use super::*;

    fn llave_de(i: u8) -> hybrid::SecretKey {
        hybrid::SecretKey {
            schnorr: schnorr::SecretKey::from_bytes(&[i; 32]).unwrap(),
            mldsa: mldsa::SecretKey::from_seed(&[i + 100; 32]),
        }
    }

    fn llaves() -> (hybrid::SecretKey, hybrid::SecretKey) {
        (llave_de(1), llave_de(2))
    }

    fn htlc(vence: u64) -> (Htlc, [u8; 32], hybrid::SecretKey, hybrid::SecretKey) {
        let (r, e) = llaves();
        let pre = [7u8; 32];
        let h = Htlc::new(
            &hex::encode(hash::sha256(&pre)),
            vence,
            &llave(&r.public()),
            &llave(&e.public()),
        )
        .unwrap();
        (h, pre, r, e)
    }

    /// Ida y vuelta por el archivo; un archivo editado, de otra red o con la dirección cambiada
    /// no se usa.
    #[test]
    fn archivo_de_ida_y_vuelta() {
        let p = ChainParams::regtest();
        let (h, ..) = htlc(500);
        let v = h.to_json(&p).unwrap();
        assert_eq!(Htlc::from_json(&p, &v).unwrap(), h);
        assert!(v["address"].as_str().unwrap().starts_with("rqt1"));
        assert!(Htlc::from_json(&ChainParams::testnet(), &v).is_err());
        let mut otra = v.clone();
        otra["vence"] = json!(501);
        let e = Htlc::from_json(&p, &otra).unwrap_err().to_string();
        assert!(e.contains("no corresponde"), "{e}");
        let mut sin = v.clone();
        sin[MARCA] = json!(2);
        assert!(Htlc::from_json(&p, &sin).is_err());
    }

    #[test]
    fn vencimiento_contra_la_punta() {
        let p = ChainParams::regtest();
        assert!(
            comprobar_vence(&p, 120, 100).is_err(),
            "20 = max_reorg_depth no alcanza"
        );
        assert!(comprobar_vence(&p, 90, 100).is_err(), "ya vencido");
        assert!(
            comprobar_vence(&p, 121, 100).unwrap().is_some(),
            "21 vale, con aviso"
        );
        assert!(comprobar_vence(&p, 820, 100).unwrap().is_none());
        assert_eq!(
            outpoint(&format!("{}:3", Hash48([1; 48]))).unwrap(),
            OutPoint {
                txid: Hash48([1; 48]),
                vout: 3
            }
        );
        assert!(outpoint("abc").is_err());
    }

    #[test]
    fn datos_invalidos() {
        let (r, e) = llaves();
        let (kr, ke) = (llave(&r.public()), llave(&e.public()));
        let h = hex::encode([1u8; 32]);
        assert!(Htlc::new(&h, 0, &kr, &ke).is_err());
        assert!(
            Htlc::new(&h, u64::from(LOCKTIME_THRESHOLD), &kr, &ke).is_err(),
            "por tiempo no"
        );
        assert!(Htlc::new(&h, 100, &kr, &kr).is_err(), "misma llave");
        assert!(Htlc::new("00", 100, &kr, &ke).is_err());
        assert!(Htlc::new(&h, 100, "zz", &ke).is_err());
    }

    /// El cobro y el reembolso que arma la cartera pasan la verificación del script de
    /// consenso; con la llave o la preimagen equivocadas no se firma nada.
    #[test]
    fn cobro_y_reembolso_verifican() {
        let (h, pre, r, e) = htlc(500);
        let raiz = h.compromiso().unwrap();
        let prev = OutPoint {
            txid: Hash48([3; 48]),
            vout: 1,
        };
        let gastada = [TxOut::pay(Amount(1_000_000), raiz)];
        let destino = Hash48([9; 48]);
        let cobro = h
            .gastar(&Rama::Cobro(pre), prev, 1_000_000, destino, 2, &r)
            .unwrap();
        assert_eq!(cobro.lock_time, 0);
        verify_input(&cobro, 0, &gastada, ScriptFlags::default()).unwrap();
        let tarifa = 1_000_000 - cobro.outputs[0].value.0;
        assert_eq!(tarifa, 2 * cobro.vsize() as u64);
        assert_eq!(h.extraer_preimagen(&cobro).unwrap(), Some(pre));

        let reemb = h
            .gastar(&Rama::Reembolso, prev, 1_000_000, destino, 1, &e)
            .unwrap();
        assert_eq!(reemb.lock_time, 500);
        assert_eq!(reemb.inputs[0].sequence, SEQUENCE_REEMBOLSO);
        verify_input(&reemb, 0, &gastada, ScriptFlags::default()).unwrap();
        assert_eq!(h.extraer_preimagen(&reemb).unwrap(), None);

        // Llave de la otra parte, preimagen equivocada, salida que no paga la tarifa.
        assert!(
            h.gastar(&Rama::Cobro(pre), prev, 1_000_000, destino, 1, &e)
                .is_err()
        );
        assert!(
            h.gastar(&Rama::Reembolso, prev, 1_000_000, destino, 1, &r)
                .is_err()
        );
        assert!(
            h.gastar(&Rama::Cobro([8; 32]), prev, 1_000_000, destino, 1, &r)
                .is_err()
        );
        // Justo en el borde: tarifa (1 quanta/vB) + MINIMO_SALIDA alcanza; un quanta menos, no.
        let vs = cobro.vsize() as u64;
        let justo = vs + MINIMO_SALIDA;
        let t = h
            .gastar(&Rama::Cobro(pre), prev, justo, destino, 1, &r)
            .unwrap();
        assert_eq!(t.outputs[0].value.0, MINIMO_SALIDA);
        assert!(
            h.gastar(&Rama::Cobro(pre), prev, justo - 1, destino, 1, &r)
                .is_err()
        );
    }
}
