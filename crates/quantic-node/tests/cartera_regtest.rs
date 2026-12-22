//! Cartera de `quantic-cli` de punta a punta contra un `quanticd` regtest real (solo en
//! 127.0.0.1, puertos efímeros, carpeta temporal): minar, esperar la madurez de la coinbase,
//! enviar, confirmar y revisar saldo e historial de las dos carteras.
//!
//! El reinicio con la cadena en disco (RocksDB) lo prueba `scripts/regtest-4-nodos.sh`: sin
//! `production` la cadena vive en memoria.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use quantic_cli::{
    cartera::{self, Cartera},
    rpc::Rpc,
};
use quantic_consensus::{ChainParams, emission::subsidy};
use quantic_testkit::red::{INTENTOS_PUERTO, dice_puerto_ocupado, puerto_libre};
use serde_json::json;

/// Frases de PRUEBA (vectores públicos de BIP-39): nunca con fondos reales.
const FRASE_1: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                       abandon abandon abandon abandon abandon abandon abandon abandon abandon \
                       abandon abandon abandon abandon abandon art";
const FRASE_2: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                       zoo zoo zoo zoo zoo vote";
const QTIC: u64 = 100_000_000;

/// `quanticd` que se mata al salir de la prueba.
struct Nodo {
    child: Child,
    dir: PathBuf,
    rpc_port: u16,
    p2p_port: u16,
}

impl Drop for Nodo {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn arrancar(nombre: &str) -> Nodo {
    arrancar_con(nombre, "")
}

/// Nodo con líneas extra en su configuración. Los puertos se eligen antes de que el nodo los
/// abra (`quantic_testkit::red::puerto_libre`): si otro proceso tomó alguno en el medio, el nodo
/// termina diciendo que estaba en uso y se vuelve a arrancar con otros, solo ante ese error.
fn arrancar_con(nombre: &str, extra: &str) -> Nodo {
    let mut ultimo = String::new();
    for _ in 0..INTENTOS_PUERTO {
        match intentar(nombre, extra) {
            Ok(n) => return n,
            Err(log) => ultimo = log,
        }
    }
    panic!("puerto ocupado en los {INTENTOS_PUERTO} intentos:\n{ultimo}");
}

/// Un intento de [`arrancar_con`]: espera a que el nodo escriba su cookie, que va después de
/// abrir los dos puertos. `Err` (con lo que escribió) solo si un puerto estaba en uso; cualquier
/// otra forma de no arrancar hace fallar la prueba.
fn intentar(nombre: &str, extra: &str) -> Result<Nodo, String> {
    let dir = std::env::temp_dir().join(format!("quantic-cartera-{nombre}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (p2p, rpc_port) = (puerto_libre(), puerto_libre());
    let cfg = dir.join("q.toml");
    std::fs::write(
        &cfg,
        format!(
            "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{p2p}'\n\
             rpc_listen = '127.0.0.1:{rpc_port}'\ndnsseed = false\nfixedseeds = false\n{extra}\n",
            dir.join("datos").display()
        ),
    )
    .unwrap();
    let log = dir.join("salida.log");
    let salida = std::fs::File::create(&log).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_quanticd"))
        .arg("--config")
        .arg(&cfg)
        .stdout(salida.try_clone().unwrap())
        .stderr(salida)
        .spawn()
        .unwrap();
    let mut nodo = Nodo {
        child,
        dir,
        rpc_port,
        p2p_port: p2p,
    };
    let cookie = nodo.dir.join("datos").join("regtest").join(".cookie");
    let start = Instant::now();
    loop {
        if cookie.exists() {
            return Ok(nodo);
        }
        if let Some(s) = nodo.child.try_wait().unwrap() {
            let texto = std::fs::read_to_string(&log).unwrap_or_default();
            if dice_puerto_ocupado(&texto) {
                return Err(texto); // al soltar `nodo` se borra su carpeta
            }
            panic!("el nodo terminó al arrancar: {s}\n{texto}");
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "el nodo no arrancó"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

async fn rpc(n: &Nodo) -> Rpc {
    let cookie = n.dir.join("datos").join("regtest").join(".cookie");
    let start = Instant::now();
    loop {
        if let Ok(t) = std::fs::read_to_string(&cookie) {
            let r = Rpc::new(format!("http://127.0.0.1:{}", n.rpc_port), t.trim().into());
            if r.call("getblockchaininfo", vec![]).await.is_ok() {
                return r;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "el nodo no arrancó"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn minar(r: &Rpc, n: u64, a: &str) {
    let ids = r
        .call("generatetoaddress", vec![json!(n), json!(a)])
        .await
        .unwrap();
    assert_eq!(ids.as_array().unwrap().len() as u64, n);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn minar_madurar_enviar_y_confirmar() {
    let nodo = arrancar("e2e");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let mut w1 = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let mut w2 = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let a1 = w1.texto(&w1.direcciones()[0]).unwrap();
    let a2 = w2.texto(&w2.direcciones()[0]).unwrap();

    // 101 bloques a w1: con la punta en 101, el próximo bloque es el 102 y solo maduran las
    // coinbase de las alturas 1 y 2 (madurez 100).
    minar(&r, 101, &a1).await;
    w1.historial(&r).await.unwrap();
    let s = cartera::saldo(&w1.monedas(&r).await.unwrap());
    assert_eq!(s.confirmado, subsidy(1) + subsidy(2));
    assert_eq!(s.inmaduro, (3..=101).map(subsidy).sum::<u64>());
    assert_eq!(s.sin_confirmar, 0);

    // Direcciones de otra red y montos imposibles: no se arma nada.
    let tqt = quantic_wallet::address::encode("tqt", &w2.direcciones()[0].commitment).unwrap();
    let e = w1.preparar_envio(&r, &tqt, QTIC, None).await.err().unwrap();
    assert!(e.to_string().contains("es de testnet"), "{e}");
    let e = w1
        .preparar_envio(&r, &a2, s.confirmado + 1, None)
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("insuficiente"), "{e}");
    let e = w1
        .preparar_envio(&r, &a2, QTIC, Some(1))
        .await
        .err()
        .unwrap();
    assert!(e.to_string().contains("menor que la mínima"), "{e}");

    // Armar sin confirmar no envía nada.
    let envio = w1
        .preparar_envio(&r, &a2, 3 * QTIC / 2, None)
        .await
        .unwrap();
    assert_eq!(
        r.call("getmempoolinfo", vec![]).await.unwrap()["size"],
        json!(0)
    );
    assert_eq!(envio.entradas, 1);
    assert_eq!(envio.tx.outputs.len(), 2);
    assert_eq!(envio.tarifa, envio.vsize * envio.tasa);
    assert!(envio.tasa >= Cartera::tasa_minima(&r).await.unwrap());
    let moneda = subsidy(1).max(subsidy(2));
    assert_eq!(envio.monto + envio.tarifa + envio.cambio, moneda);
    // Firma híbrida: la hoja A con Schnorr (64 B) + ML-DSA-87 (4 627 B).
    assert_eq!(envio.tx.inputs[0].witness.0[2].len(), 64 + 4_627);

    let txid = cartera::enviar(&r, &envio).await.unwrap();
    let mp = r.call("getrawmempool", vec![]).await.unwrap();
    assert_eq!(mp, json!([txid]));

    // Sin confirmar: w1 ve gastada su moneda y el cambio en camino; w2, lo que recibe.
    let s1 = cartera::saldo(&w1.monedas(&r).await.unwrap());
    assert_eq!(s1.confirmado, subsidy(1) + subsidy(2) - moneda);
    assert_eq!(
        s1.sin_confirmar,
        i128::from(envio.cambio) - i128::from(moneda)
    );
    w2.historial(&r).await.unwrap();
    let s2 = cartera::saldo(&w2.monedas(&r).await.unwrap());
    assert_eq!(
        (s2.confirmado, s2.sin_confirmar),
        (0, i128::from(3 * QTIC / 2))
    );
    // Un segundo envío no vuelve a gastar la moneda que ya gasta la mempool.
    let otro = w1.preparar_envio(&r, &a2, QTIC / 10, None).await.unwrap();
    assert_ne!(otro.tx.inputs[0].prevout, envio.tx.inputs[0].prevout);

    // Se confirma en el próximo bloque (que también paga a w1, así que madura la coinbase 3).
    minar(&r, 1, &a1).await;
    assert_eq!(r.call("getrawmempool", vec![]).await.unwrap(), json!([]));
    let s2 = cartera::saldo(&w2.monedas(&r).await.unwrap());
    assert_eq!(
        s2,
        cartera::Saldo {
            confirmado: 3 * QTIC / 2,
            inmaduro: 0,
            sin_confirmar: 0
        }
    );
    let (h2, _) = w2.historial(&r).await.unwrap();
    assert_eq!(h2.len(), 1);
    assert_eq!(
        (h2[0].txid.as_str(), h2[0].height, h2[0].received),
        (txid.as_str(), Some(102), 3 * QTIC / 2)
    );
    let (h1, usadas) = w1.historial(&r).await.unwrap();
    let mov = h1.iter().find(|m| m.txid == txid).unwrap();
    assert_eq!(mov.neto(), -i128::from(envio.monto + envio.tarifa));
    assert_eq!(h1.iter().filter(|m| m.coinbase).count(), 102);
    // El cambio fue a la primera dirección de cambio, que ahora figura como usada.
    let cambio0 = w1
        .direcciones()
        .iter()
        .find(|d| d.change && d.index == 0)
        .unwrap();
    assert!(usadas.contains(&cambio0.commitment));
    let s1 = cartera::saldo(&w1.monedas(&r).await.unwrap());
    assert_eq!(s1.sin_confirmar, 0);
    assert_eq!(
        s1.confirmado,
        subsidy(1) + subsidy(2) + subsidy(3) - moneda + envio.cambio
    );

    // `address` marca las direcciones que ya recibieron fondos: la 0 de cada cartera y el
    // cambio 0 de w1; la 1 de recepción de w1 no.
    let rec1 = w1
        .direcciones()
        .iter()
        .find(|d| !d.change && d.index == 1)
        .unwrap()
        .commitment;
    let pedidas = [
        w1.direcciones()[0].commitment,
        rec1,
        cambio0.commitment,
        w2.direcciones()[0].commitment,
    ];
    let recibieron = cartera::recibieron(&r, &pedidas).await.unwrap();
    assert!(recibieron.contains(&pedidas[0]));
    assert!(!recibieron.contains(&rec1));
    assert!(recibieron.contains(&pedidas[2]));
    assert!(recibieron.contains(&pedidas[3]));
    assert_eq!(
        cartera::estado_direccion(Some(recibieron.contains(&rec1))),
        "sin usar"
    );
}

/// Coinbase maduras de w1 con la punta en `tip` (todas las alturas 1..=`minadas` son suyas):
/// madura la de la altura h si h + 100 ≤ tip + 1.
fn maduras(tip: u64, minadas: u64) -> u64 {
    (1..=minadas.min(tip.saturating_sub(99))).map(subsidy).sum()
}

/// Envíos con varias entradas y cambio, y sin cambio (el sobrante va a la tarifa), de punta a
/// punta: lo que arma la cartera, lo que acepta el nodo y los saldos después de confirmar.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn varias_entradas_con_cambio_y_sin_cambio() {
    let nodo = arrancar("entradas");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let mut w1 = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let mut w2 = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let a1 = w1.texto(&w1.direcciones()[0]).unwrap();
    let a2 = w2.texto(&w2.direcciones()[0]).unwrap();
    // Los bloques de confirmación van a un compromiso que no es de ninguna cartera.
    let nadie =
        quantic_wallet::address::encode(p.hrp, &quantic_primitives::Hash48([9; 48])).unwrap();
    let cambio = |w: &Cartera, i: u32| {
        let d = w
            .direcciones()
            .iter()
            .find(|d| d.change && d.index == i)
            .unwrap()
            .clone();
        (w.texto(&d).unwrap(), d.commitment)
    };

    // Punta en 103: maduran las coinbase 1 a 4, todas de 6 QTIC.
    minar(&r, 103, &a1).await;
    w1.historial(&r).await.unwrap();
    let antes = cartera::saldo(&w1.monedas(&r).await.unwrap());
    assert_eq!(antes.confirmado, maduras(103, 103));
    assert_eq!(antes.confirmado, 4 * subsidy(1));

    // 1) 13 QTIC con monedas de 6: hacen falta 3 entradas, y sobra para un cambio.
    let monto = 2 * subsidy(1) + QTIC;
    let a = w1.preparar_envio(&r, &a2, monto, None).await.unwrap();
    assert_eq!(a.entradas, 3);
    assert_eq!(a.tx.inputs.len(), 3);
    assert_eq!(a.tx.outputs.len(), 2);
    assert_eq!(a.monto + a.tarifa + a.cambio, 3 * subsidy(1));
    assert_eq!(a.tarifa, a.vsize * a.tasa);
    assert!(a.cambio >= cartera::CAMBIO_MINIMO);
    let (dir_cambio0, c0) = cambio(&w1, 0);
    assert_eq!(a.direccion_cambio.as_deref(), Some(dir_cambio0.as_str()));
    assert_eq!(a.tx.outputs[1].commitment, c0);
    assert_eq!(a.tx.outputs[1].value.0, a.cambio);
    // Cada entrada lleva su firma híbrida (Schnorr + ML-DSA-87) y gasta una moneda distinta.
    for i in &a.tx.inputs {
        assert_eq!(i.witness.0[2].len(), 64 + 4_627);
    }
    let mut prev: Vec<_> = a.tx.inputs.iter().map(|i| i.prevout).collect();
    prev.dedup();
    assert_eq!(prev.len(), 3);
    let txid_a = cartera::enviar(&r, &a).await.unwrap();
    minar(&r, 1, &nadie).await;
    assert_eq!(r.call("getrawmempool", vec![]).await.unwrap(), json!([]));

    // w1: le queda lo maduro menos lo que salió; el cambio, confirmado y gastable.
    let (h1, usadas) = w1.historial(&r).await.unwrap();
    assert!(usadas.contains(&c0));
    let mov = h1.iter().find(|m| m.txid == txid_a).unwrap();
    assert_eq!(mov.neto(), -i128::from(a.monto + a.tarifa));
    let s1 = cartera::saldo(&w1.monedas(&r).await.unwrap());
    assert_eq!(s1.confirmado, maduras(104, 103) - a.monto - a.tarifa);
    assert_eq!(s1.sin_confirmar, 0);
    // w2 recibió 13 QTIC en una sola moneda.
    w2.historial(&r).await.unwrap();
    let ms2 = w2.monedas(&r).await.unwrap();
    assert_eq!(ms2.len(), 1);
    assert_eq!(cartera::saldo(&ms2).confirmado, monto);

    // El próximo envío de w1 manda el cambio a la siguiente dirección de cambio.
    let siguiente = w1.preparar_envio(&r, &a2, QTIC, None).await.unwrap();
    let (dir_cambio1, _) = cambio(&w1, 1);
    assert_eq!(
        siguiente.direccion_cambio.as_deref(),
        Some(dir_cambio1.as_str())
    );

    // 2) Sin cambio: w2 manda su moneda de 13 QTIC dejando 1 quanta menos que la tarifa con
    //    cambio. Con cambio no alcanza (el cambio sería negativo); sin cambio sí, y el sobrante
    //    va a la tarifa.
    let prueba = w2.preparar_envio(&r, &a1, QTIC, None).await.unwrap();
    assert_eq!(prueba.entradas, 1);
    let tasa = prueba.tasa;
    let tarifa_con_cambio = prueba.vsize * tasa;
    let monto_b = monto - tarifa_con_cambio + 1;
    let b = w2
        .preparar_envio(&r, &a1, monto_b, Some(tasa))
        .await
        .unwrap();
    assert_eq!(b.entradas, 1);
    assert_eq!(b.tx.outputs.len(), 1);
    assert_eq!(b.cambio, 0);
    assert_eq!(b.direccion_cambio, None);
    assert_eq!(b.tarifa, monto - monto_b);
    assert!(
        b.tarifa >= b.vsize * tasa,
        "la tarifa paga al menos la tasa"
    );
    assert!(b.tarifa - b.vsize * tasa < cartera::CAMBIO_MINIMO);
    let txid_b = cartera::enviar(&r, &b).await.unwrap();
    minar(&r, 1, &nadie).await;
    assert_eq!(r.call("getrawmempool", vec![]).await.unwrap(), json!([]));
    let (h2, _) = w2.historial(&r).await.unwrap();
    let mov = h2.iter().find(|m| m.txid == txid_b).unwrap();
    assert_eq!(mov.neto(), -i128::from(monto));
    assert_eq!(
        cartera::saldo(&w2.monedas(&r).await.unwrap()),
        cartera::Saldo::default()
    );
    let s1 = cartera::saldo(&w1.monedas(&r).await.unwrap());
    assert_eq!(
        s1.confirmado,
        maduras(105, 103) - a.monto - a.tarifa + monto_b
    );
}

async fn esperar(desc: &str, mut ok: impl AsyncFnMut() -> bool) {
    let start = Instant::now();
    while !ok().await {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "no llegó: {desc}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Lo que responden los dos nodos para estos compromisos, sin el campo que no depende de la
/// cadena.
async fn escaneos(r: &Rpc, cs: &[String]) -> (serde_json::Value, serde_json::Value) {
    (
        r.call("scanutxos", vec![json!(cs)]).await.unwrap(),
        r.call("scanhistory", vec![json!(cs)]).await.unwrap(),
    )
}

/// Un nodo con `txindex` y `addrindex` y otro sin índices que sincroniza del primero (los dos
/// en 127.0.0.1): misma cadena, y `scanutxos`/`scanhistory` responden exactamente lo mismo, con
/// monedas en la mempool, después de un envío con 3 entradas y después de uno sin cambio. Los
/// RPC nuevos responden con el índice y fallan con un error claro sin él.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn indices_responden_igual_que_el_barrido() {
    let a = arrancar_con("idx", "txindex = true\naddrindex = true");
    let ra = rpc(&a).await;
    let b = arrancar_con("sinidx", &format!("connect = ['127.0.0.1:{}']", a.p2p_port));
    let rb = rpc(&b).await;
    let p = ChainParams::regtest();
    let mut w1 = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let mut w2 = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let a1 = w1.texto(&w1.direcciones()[0]).unwrap();
    let a2 = w2.texto(&w2.direcciones()[0]).unwrap();
    let cs: Vec<String> = w1
        .direcciones()
        .iter()
        .chain(w2.direcciones())
        .map(|d| d.commitment.to_string())
        .collect();
    let nadie =
        quantic_wallet::address::encode(p.hrp, &quantic_primitives::Hash48([9; 48])).unwrap();
    let igual = async |paso: &str| {
        esperar(paso, async || {
            let ta = ra.call("getbestblockhash", vec![]).await.unwrap();
            let tb = rb.call("getbestblockhash", vec![]).await.unwrap();
            let ma = ra.call("getrawmempool", vec![]).await.unwrap();
            let mb = rb.call("getrawmempool", vec![]).await.unwrap();
            ta == tb && ma == mb
        })
        .await;
        assert_eq!(escaneos(&ra, &cs).await, escaneos(&rb, &cs).await, "{paso}");
    };

    assert_eq!(
        ra.call("getindexinfo", vec![]).await.unwrap(),
        json!({
            "txindex": {"synced": true, "best_block_height": 0},
            "addrindex": {"synced": true, "best_block_height": 0},
        })
    );
    assert_eq!(rb.call("getindexinfo", vec![]).await.unwrap(), json!({}));
    let e = rb
        .call("getaddressbalance", vec![json!([a1])])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("addrindex está apagado"), "{e}");

    minar(&ra, 103, &a1).await;
    igual("103 bloques").await;

    // Envío de 13 QTIC con 3 entradas, todavía en la mempool de los dos.
    w1.historial(&ra).await.unwrap();
    let envio = w1
        .preparar_envio(&ra, &a2, 2 * subsidy(1) + QTIC, None)
        .await
        .unwrap();
    assert_eq!(envio.entradas, 3);
    let txid = cartera::enviar(&ra, &envio).await.unwrap();
    igual("envío en la mempool").await;
    minar(&ra, 1, &nadie).await;
    igual("envío confirmado").await;

    // Con txindex se encuentra sin el id del bloque; sin él, el error lo dice.
    let tx = ra
        .call("getrawtransaction", vec![json!(txid), json!(true)])
        .await
        .unwrap();
    assert_eq!(tx["txid"], json!(txid));
    assert_eq!(tx["confirmations"], json!(1));
    assert_eq!(
        tx["blockhash"],
        ra.call("getbestblockhash", vec![]).await.unwrap()
    );
    let e = rb
        .call("getrawtransaction", vec![json!(txid)])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("txindex"), "{e}");

    // Los RPC de direcciones.
    let bal = ra
        .call("getaddressbalance", vec![json!([a2])])
        .await
        .unwrap();
    assert_eq!(
        bal,
        json!({"balance": envio.monto, "immature": 0, "received": envio.monto, "height": 104})
    );
    let u = ra
        .call("getaddressutxos", vec![json!([a2, a2])])
        .await
        .unwrap();
    assert_eq!(
        u.as_array().unwrap().len(),
        1,
        "la dirección repetida cuenta una vez"
    );
    assert_eq!(
        (
            u[0]["txid"].clone(),
            u[0]["vout"].clone(),
            u[0]["value"].clone()
        ),
        (json!(txid), json!(0), json!(envio.monto))
    );
    let t1 = ra.call("getaddresstxids", vec![json!([a1])]).await.unwrap();
    assert_eq!(t1.as_array().unwrap().len(), 104, "103 coinbase y el envío");
    assert_eq!(t1[103], json!(txid));
    let rango = ra
        .call("getaddresstxids", vec![json!([a1]), json!(104), json!(200)])
        .await
        .unwrap();
    assert_eq!(rango, json!([txid]));
    let bal1 = ra
        .call("getaddressbalance", vec![json!([a1])])
        .await
        .unwrap();
    assert_eq!(
        bal1["immature"],
        json!((6..=103).map(subsidy).sum::<u64>()),
        "con la punta en 104 maduraron las coinbase 1 a 5"
    );
    let tqt = quantic_wallet::address::encode("tqt", &w2.direcciones()[0].commitment).unwrap();
    let e = ra
        .call("getaddressbalance", vec![json!([tqt])])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("dirección inválida para regtest"), "{e}");

    // Envío sin cambio de w2 (el sobrante va a la tarifa).
    w2.historial(&ra).await.unwrap();
    let prueba = w2.preparar_envio(&ra, &a1, QTIC, None).await.unwrap();
    let monto = envio.monto - prueba.vsize * prueba.tasa + 1;
    let sin_cambio = w2
        .preparar_envio(&ra, &a1, monto, Some(prueba.tasa))
        .await
        .unwrap();
    assert_eq!(sin_cambio.tx.outputs.len(), 1);
    cartera::enviar(&ra, &sin_cambio).await.unwrap();
    igual("envío sin cambio en la mempool").await;
    minar(&ra, 2, &nadie).await;
    igual("envío sin cambio confirmado").await;
    assert_eq!(
        ra.call("getaddressbalance", vec![json!([a2])])
            .await
            .unwrap()["balance"],
        json!(0)
    );
}

/// Con poda, `txindex` o `addrindex` no arrancan: el nodo sale con un error que lo explica.
#[test]
fn indices_con_poda_no_arranca() {
    // Desde #119 el puerto RPC se abre antes de esta comprobación: si estaba en uso, el error
    // sería ese y no el de los índices. Solo en ese caso se vuelve a intentar con otro puerto.
    for idx in ["txindex = true", "addrindex = true"] {
        let mut intentos = 0;
        let err = loop {
            intentos += 1;
            let (estado, err) = poda_con(idx);
            if dice_puerto_ocupado(&err) && intentos < INTENTOS_PUERTO {
                continue;
            }
            assert!(!estado.success(), "{idx}");
            break err;
        };
        assert!(
            err.contains("todos los bloques") && err.contains("prune_mb"),
            "{err}"
        );
    }
}

/// Arranca un nodo con poda e `idx`, que no debe arrancar, y devuelve cómo terminó y su stderr.
fn poda_con(idx: &str) -> (std::process::ExitStatus, String) {
    let dir = std::env::temp_dir().join(format!("quantic-poda-idx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("q.toml");
    std::fs::write(
        &cfg,
        format!(
            "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{}'\n\
             rpc_listen = '127.0.0.1:{}'\ndnsseed = false\nfixedseeds = false\n\
             prune_mb = 20000\n{idx}\n",
            dir.join("datos").display(),
            puerto_libre(),
            puerto_libre()
        ),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_quanticd"))
        .arg("--config")
        .arg(&cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            panic!("{idx} con poda arrancó");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    (status, err)
}

/// `blocknotify` con un `quanticd` real: el comando recibe el id de cada punta nueva; uno que
/// falla no detiene el nodo. `waitfornewblock` y `waitforblockheight` esperan sin bloquear el
/// RPC.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocknotify_y_esperas() {
    use std::os::unix::fs::PermissionsExt;
    let d = std::env::temp_dir().join(format!("quantic-avisos-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let out = d.join("hashes");
    let script = d.join("aviso.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\n", out.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let nodo = arrancar_con(
        "avisos",
        &format!("blocknotify = ['{}', '%s']", script.display()),
    );
    let r = rpc(&nodo).await;
    let a = ChainParams::regtest();
    let dir = quantic_wallet::address::encode(a.hrp, &quantic_primitives::Hash48([3; 48])).unwrap();

    // Espera larga mientras otro pedido mina: la espera devuelve la punta nueva.
    let url = format!("http://127.0.0.1:{}", nodo.rpc_port);
    let cookie = nodo.dir.join("datos").join("regtest").join(".cookie");
    let token = std::fs::read_to_string(&cookie).unwrap().trim().to_string();
    let espera = tokio::spawn({
        let (url, token) = (url.clone(), token.clone());
        async move {
            Rpc::new(url, token)
                .call("waitfornewblock", vec![json!(30_000)])
                .await
                .unwrap()
        }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    // El RPC responde mientras hay una espera abierta.
    let t = Instant::now();
    r.call("getblockcount", vec![]).await.ok();
    r.call("getbestblockhash", vec![]).await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    minar(&r, 1, &dir).await;
    let tip = r.call("getbestblockhash", vec![]).await.unwrap();
    let v = espera.await.unwrap();
    assert_eq!(
        (v["hash"].clone(), v["height"].clone()),
        (tip.clone(), json!(1))
    );
    // blocknotify recibió ese id.
    esperar("blocknotify", async || {
        std::fs::read_to_string(&out)
            .unwrap_or_default()
            .lines()
            .any(|l| json!(l) == tip)
    })
    .await;
    // waitforblockheight: una altura ya alcanzada responde enseguida; una futura vence el plazo.
    let v = r
        .call("waitforblockheight", vec![json!(1), json!(5_000)])
        .await
        .unwrap();
    assert_eq!(v["height"], json!(1));
    let t = Instant::now();
    let v = r
        .call("waitforblockheight", vec![json!(50), json!(300)])
        .await
        .unwrap();
    assert_eq!(v["height"], json!(1));
    assert!(t.elapsed() >= Duration::from_millis(250));
    let e = r
        .call("waitforblockheight", vec![])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("falta la altura"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
}

/// Un `blocknotify` que falla siempre no detiene el nodo ni la minería.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocknotify_que_falla_no_detiene_el_nodo() {
    let nodo = arrancar_con("avisofalla", "blocknotify = '/bin/false %s'");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let dir = quantic_wallet::address::encode(p.hrp, &quantic_primitives::Hash48([4; 48])).unwrap();
    for _ in 0..5 {
        minar(&r, 2, &dir).await;
    }
    let info = r.call("getblockchaininfo", vec![]).await.unwrap();
    assert_eq!(info["blocks"], json!(10));
}

/// Un `blocknotify` mal escrito (sin ruta absoluta o sin `%s`) se rechaza al arrancar.
#[cfg(unix)]
#[test]
fn blocknotify_mal_escrito_no_arranca() {
    for (cfg, msg) in [
        ("blocknotify = 'curl %s'", "ruta absoluta"),
        ("blocknotify = ['/bin/true']", "%s"),
    ] {
        let dir = std::env::temp_dir().join(format!("quantic-bn-mal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("q.toml");
        std::fs::write(
            &f,
            format!(
                "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{}'\n\
                 rpc_listen = '127.0.0.1:{}'\ndnsseed = false\nfixedseeds = false\n{cfg}\n",
                dir.join("datos").display(),
                puerto_libre(),
                puerto_libre()
            ),
        )
        .unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_quanticd"))
            .arg("--config")
            .arg(&f)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success(), "{cfg}");
        assert!(err.contains(msg), "{cfg}: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Tx sin firmar de punta a punta: el nodo (sin llaves) arma la tx y el QPSBT, la cartera lo
/// firma sin red y el nodo la acepta. También `validateaddress` y `decoderawtransaction`, y un
/// QPSBT con un valor de entrada falso que el firmante rechaza.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn crear_firmar_fuera_y_enviar() {
    use quantic_wallet::qpsbt::Qpsbt;
    let nodo = arrancar("qpsbt");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let mut w1 = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let w2 = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let a1 = w1.texto(&w1.direcciones()[0]).unwrap();
    let cambio = w1
        .texto(w1.direcciones().iter().find(|d| d.change).unwrap())
        .unwrap();
    let a2 = w2.texto(&w2.direcciones()[0]).unwrap();
    minar(&r, 2, &a1).await;
    minar(&r, 100, &a2).await;

    // validateaddress: de esta red, de otra, basura.
    let v = r.call("validateaddress", vec![json!(a1)]).await.unwrap();
    assert_eq!(v["isvalid"], json!(true));
    assert_eq!(
        v["commitment"],
        json!(w1.direcciones()[0].commitment.to_string())
    );
    let otra = quantic_wallet::address::encode("qt", &w1.direcciones()[0].commitment).unwrap();
    let v = r.call("validateaddress", vec![json!(otra)]).await.unwrap();
    assert_eq!(v["isvalid"], json!(false));
    assert!(v["error"].as_str().unwrap().contains("otra red"), "{v}");
    let v = r
        .call("validateaddress", vec![json!("rqt1nada")])
        .await
        .unwrap();
    assert_eq!(v["isvalid"], json!(false));

    // Las dos coinbase maduras de w1.
    let u = r
        .call(
            "scanutxos",
            vec![json!([w1.direcciones()[0].commitment.to_string()])],
        )
        .await
        .unwrap();
    let mut ins: Vec<serde_json::Value> = u["confirmed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| json!({ "txid": x["txid"], "vout": x["vout"] }))
        .collect();
    ins.sort_by_key(|x| x["txid"].as_str().unwrap().to_string());
    assert_eq!(ins.len(), 2);
    let total = 2 * subsidy(1);
    let tarifa = 20_000;
    // En lista, el orden de las salidas es el dado (en un objeto JSON queda el alfabético).
    let salidas = json!([{ a2.clone(): 7 * QTIC }, { cambio.clone(): total - 7 * QTIC - tarifa }]);

    // createrawtransaction y decoderawtransaction.
    let raw = r
        .call("createrawtransaction", vec![json!(ins), salidas.clone()])
        .await
        .unwrap();
    let d = r
        .call("decoderawtransaction", vec![raw.clone()])
        .await
        .unwrap();
    assert_eq!(d["vin"].as_array().unwrap().len(), 2);
    assert_eq!(d["vout"][0]["value"], json!(7 * QTIC));
    let e = r
        .call(
            "decoderawtransaction",
            vec![json!(format!("{}00", raw.as_str().unwrap()))],
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("mal formada"), "{e}");

    // createqpsbt y decodeqpsbt: tarifa y tamaño previsto (≈7 KB por entrada).
    let hexq = r
        .call("createqpsbt", vec![json!(ins), salidas.clone()])
        .await
        .unwrap();
    let d = r.call("decodeqpsbt", vec![hexq.clone()]).await.unwrap();
    assert_eq!(d["fee"], json!(tarifa));
    assert_eq!(d["total_in"], json!(total));
    let vs = d["vsize_estimated"].as_u64().unwrap();
    // ≈7 KB por entrada; en vbytes, ≈1 900 (el testigo cuenta 1/4).
    assert!((3_600..4_200).contains(&vs), "{vs}");
    let bytes = d["size_estimated"].as_u64().unwrap();
    assert!((14_000..16_000).contains(&bytes), "{bytes}");
    assert_eq!(d["inputs"][0]["address"], json!(a1));

    // Firma sin red con la cartera; la tx entra en la mempool y se confirma.
    let q = Qpsbt::from_hex(hexq.as_str().unwrap(), p.magic).unwrap();
    let f = w1.preparar_qpsbt(q.clone(), 100).unwrap();
    assert_eq!((f.tarifa, f.vsize), (tarifa, vs));
    assert_eq!(
        f.salidas[1].2,
        Some(true),
        "el cambio se reconoce como propio"
    );
    assert_eq!(f.salidas[0].2, None);
    f.comprobar(cartera::TASA_MAXIMA_POR_DEFECTO).unwrap();
    let tx = w1.firmar_qpsbt(&f).unwrap();
    assert_eq!(tx.vsize() as u64, vs);
    assert_eq!(
        quantic_primitives::Encodable::to_bytes(&tx).len() as u64,
        bytes
    );
    // Otra cartera no la firma.
    let mut w2b = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let e = w2b.preparar_qpsbt(q.clone(), 40).err().unwrap().to_string();
    assert!(e.contains("no es de esta cartera"), "{e}");
    let txid = r
        .call(
            "sendrawtransaction",
            vec![json!(hex::encode(quantic_primitives::Encodable::to_bytes(
                &tx
            )))],
        )
        .await
        .unwrap();
    minar(&r, 1, &a2).await;
    let v = r
        .call("gettxout", vec![txid.clone(), json!(0)])
        .await
        .unwrap();
    assert_eq!(v["value"], json!(7 * QTIC));

    // Valor de entrada falso: el nodo no lo arma, pero alguien podría editar el archivo. El
    // firmante lo rechaza (la tx anterior dice otra cosa), con o sin tx anterior inventada.
    let mut falso = q.clone();
    falso.inputs[0].value += 5 * QTIC;
    let e = Qpsbt::from_hex(&falso.to_hex(), p.magic)
        .unwrap_err()
        .to_string();
    assert!(e.contains("valor o compromiso falsos"), "{e}");
    let e = w1
        .preparar_qpsbt(falso.clone(), 100)
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("valor o compromiso falsos"), "{e}");
    falso.inputs[0].prev_tx.outputs[0].value.0 += 5 * QTIC;
    let e = w1.preparar_qpsbt(falso, 100).err().unwrap().to_string();
    assert!(e.contains("otro txid"), "{e}");

    // createqpsbt rechaza entradas ya gastadas.
    let e = r
        .call("createqpsbt", vec![json!(ins), salidas])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("ya se gastó"), "{e}");
}

/// Cartera vigilada del nodo, sin llaves: importar direcciones, depósito y confirmaciones,
/// coinbase inmadura que no cuenta, reorganización que saca el depósito (aparece en `removed`
/// y vuelve a la mempool), `getnewaddress` hasta agotarse y `txnotify` (Unix).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cartera_vigilada_deposito_reorg_y_coinbase() {
    let d = std::env::temp_dir().join(format!("quantic-vigilada-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    #[cfg(unix)]
    let txs = d.join("txs");
    // txnotify con un script de shell: solo en Unix (cfg, no cfg!: PermissionsExt no existe en
    // Windows).
    #[cfg(unix)]
    let extra = {
        use std::os::unix::fs::PermissionsExt;
        let script = d.join("tx.sh");
        std::fs::write(
            &script,
            format!("#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\n", txs.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("txnotify = ['{}', '%s']", script.display())
    };
    #[cfg(not(unix))]
    let extra = String::new();
    let a = arrancar_con("vig-a", &extra);
    let ra = rpc(&a).await;
    let b = arrancar_con("vig-b", &format!("connect = ['127.0.0.1:{}']", a.p2p_port));
    let rb = rpc(&b).await;
    let p = ChainParams::regtest();
    let mut pagador = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let dir_pagador = pagador.texto(&pagador.direcciones()[0]).unwrap();
    // Direcciones del exchange (FRASE_2): recepción 0..4, como las exporta la CLI.
    let ex = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let recep: Vec<String> = ex
        .direcciones()
        .iter()
        .filter(|d| !d.change)
        .take(4)
        .map(|d| ex.texto(d).unwrap())
        .collect();
    let doc = json!({
        "quantic_direcciones": 1,
        "network": "regtest",
        "account": 0,
        "change": 0,
        "addresses": recep.iter().enumerate()
            .map(|(i, a)| json!({ "index": i, "change": 0, "address": a }))
            .collect::<Vec<_>>(),
    });
    let archivo = d.join("direcciones.json");
    std::fs::write(&archivo, doc.to_string()).unwrap();
    let v = ra
        .call(
            "importaddresses",
            vec![json!(archivo.display().to_string()), json!("depositos")],
        )
        .await
        .unwrap();
    assert_eq!(v["imported"], json!(4));
    // Otra vez: ninguna nueva. De otra red: error.
    let v = ra
        .call("importaddresses", vec![json!([recep[0]])])
        .await
        .unwrap();
    assert_eq!(
        (v["imported"].clone(), v["already_watched"].clone()),
        (json!(0), json!(1))
    );
    let mut otra = doc.clone();
    otra["network"] = json!("testnet");
    let e = ra
        .call("importaddresses", vec![otra])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("otra red"), "{e}");

    minar(&ra, 101, &dir_pagador).await;
    esperar("B sincroniza", async || {
        rb.call("getblockchaininfo", vec![]).await.unwrap()["blocks"] == json!(101)
    })
    .await;
    // Partición: A y B dejan de hablarse.
    for r in [&ra, &rb] {
        r.call("setban", vec![json!("127.0.0.1"), json!("add")])
            .await
            .unwrap();
    }
    esperar("sin pares", async || {
        ra.call("getconnectioncount", vec![]).await.unwrap() == json!(0)
            && rb.call("getconnectioncount", vec![]).await.unwrap() == json!(0)
    })
    .await;

    // Depósito de 3 QTIC a la dirección 0 del exchange.
    let e = pagador
        .preparar_envio(&ra, &recep[0], 3 * QTIC, None)
        .await
        .unwrap();
    let txid = cartera::enviar(&ra, &e).await.unwrap();
    let v = ra.call("getbalance", vec![json!(0)]).await.unwrap();
    assert_eq!(v, json!(3 * QTIC), "minconf 0 cuenta la mempool");
    assert_eq!(ra.call("getbalance", vec![]).await.unwrap(), json!(0));
    let t = ra.call("gettransaction", vec![json!(txid)]).await.unwrap();
    assert_eq!(t["confirmations"], json!(0));
    assert_eq!(t["amount"], json!(3 * QTIC));
    let antes = ra.call("getbestblockhash", vec![]).await.unwrap();
    minar(&ra, 1, &dir_pagador).await;
    let s = ra
        .call("listsinceblock", vec![antes.clone()])
        .await
        .unwrap();
    let filas = s["transactions"].as_array().unwrap();
    assert_eq!(filas.len(), 1, "{s}");
    assert_eq!(filas[0]["category"], json!("receive"));
    assert_eq!(filas[0]["address"], json!(recep[0]));
    assert_eq!(filas[0]["label"], json!("depositos"));
    assert_eq!(filas[0]["confirmations"], json!(1));
    assert_eq!(s["safemode"], json!(false));
    assert!(s["removed"].as_array().unwrap().is_empty());
    minar(&ra, 1, &dir_pagador).await;
    let t = ra.call("gettransaction", vec![json!(txid)]).await.unwrap();
    assert_eq!(t["confirmations"], json!(2), "las confirmaciones suben");
    assert_eq!(
        ra.call("getbalance", vec![]).await.unwrap(),
        json!(3 * QTIC)
    );
    assert_eq!(
        ra.call("getreceivedbyaddress", vec![json!(recep[0]), json!(2)])
            .await
            .unwrap(),
        json!(3 * QTIC)
    );
    let u = ra.call("listunspent", vec![]).await.unwrap();
    assert_eq!(u.as_array().unwrap().len(), 1);
    assert_eq!(
        u[0]["path"],
        json!({ "account": 0, "change": 0, "index": 0 })
    );
    let visto = ra.call("getbestblockhash", vec![]).await.unwrap();

    // B, sin el depósito, mina una rama más larga desde la 101.
    minar(&rb, 5, &dir_pagador).await;
    for r in [&ra, &rb] {
        r.call("clearbanned", vec![]).await.unwrap();
    }
    rb.call(
        "addnode",
        vec![json!(format!("127.0.0.1:{}", a.p2p_port)), json!("onetry")],
    )
    .await
    .unwrap();
    let punta_b = rb.call("getbestblockhash", vec![]).await.unwrap();
    esperar("A se reorganiza a la rama de B", async || {
        ra.call("getbestblockhash", vec![]).await.unwrap() == punta_b
    })
    .await;
    // El depósito salió del bloque: en `removed`, con el bloque viejo; vuelve a la mempool.
    let s = ra
        .call("listsinceblock", vec![visto.clone()])
        .await
        .unwrap();
    let removed = s["removed"].as_array().unwrap();
    assert!(
        removed
            .iter()
            .any(|f| f["txid"] == json!(txid) && f["category"] == json!("receive")),
        "{s}"
    );
    let t = ra.call("gettransaction", vec![json!(txid)]).await.unwrap();
    assert_eq!(t["confirmations"], json!(0));
    assert_eq!(t["in_mempool"], json!(true));
    assert_eq!(ra.call("getbalance", vec![]).await.unwrap(), json!(0));

    // Coinbase a la dirección 1: inmadura, no cuenta en el saldo.
    minar(&ra, 1, &recep[1]).await;
    let u = ra.call("listunspent", vec![]).await.unwrap();
    let cb = u
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["address"] == json!(recep[1]))
        .unwrap();
    assert_eq!(
        (cb["coinbase"].clone(), cb["spendable"].clone()),
        (json!(true), json!(false))
    );
    let bal = ra
        .call("getbalance", vec![])
        .await
        .unwrap()
        .as_u64()
        .unwrap();
    assert_eq!(
        bal,
        3 * QTIC,
        "el depósito volvió a confirmarse; la coinbase no cuenta"
    );
    let l = ra.call("listtransactions", vec![]).await.unwrap();
    assert!(
        l.as_array()
            .unwrap()
            .iter()
            .any(|f| f["category"] == json!("immature") && f["address"] == json!(recep[1])),
        "{l}"
    );

    // getnewaddress: las libres (2 y 3), después error.
    let n1 = ra
        .call("getnewaddress", vec![json!("cliente-1")])
        .await
        .unwrap();
    assert_eq!(n1, json!(recep[2]));
    let w = ra.call("getwalletinfo", vec![]).await.unwrap();
    assert_eq!(w["receive_free"], json!(1));
    assert_eq!(w["private_keys"], json!(false));
    let n2 = ra.call("getnewaddress", vec![]).await.unwrap();
    assert_eq!(n2, json!(recep[3]));
    let w = ra.call("getwalletinfo", vec![]).await.unwrap();
    assert!(w["warning"].as_str().unwrap().contains("--exportar"), "{w}");
    let e = ra
        .call("getnewaddress", vec![])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("no quedan direcciones"), "{e}");

    // txnotify: el depósito al entrar en la mempool y otra vez en cada bloque que lo confirmó.
    #[cfg(unix)]
    esperar("txnotify", async || {
        std::fs::read_to_string(&txs)
            .unwrap_or_default()
            .lines()
            .filter(|l| *l == txid)
            .count()
            >= 3
    })
    .await;
    let _ = std::fs::remove_dir_all(&d);
}

/// Retiros: `enviar` a 50 destinos en una tx; `walletcreatefundedqpsbt` del nodo vigilado
/// (sin llaves) con 50 destinos, el cambio a la rama de cambio, el tope de tamaño de la
/// política respetado y `consolidar`. Lo firma la cartera sin red y el nodo lo acepta.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retiros_a_50_destinos_y_consolidacion() {
    let nodo = arrancar("retiros");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let mut pagador = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let dir_pagador = pagador.texto(&pagador.direcciones()[0]).unwrap();
    let mut ex = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let doc = |change: u32| {
        let v: Vec<serde_json::Value> = ex
            .direcciones()
            .iter()
            .filter(|d| u32::from(d.change) == change)
            .take(4)
            .map(|d| json!({ "index": d.index, "change": change, "address": ex.texto(d).unwrap() }))
            .collect();
        json!({ "quantic_direcciones": 1, "network": "regtest", "account": 0, "addresses": v })
    };
    let recep: Vec<String> = doc(0)["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["address"].as_str().unwrap().to_string())
        .collect();
    let cambios: Vec<String> = doc(1)["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["address"].as_str().unwrap().to_string())
        .collect();
    r.call("importaddresses", vec![doc(0), json!("depositos")])
        .await
        .unwrap();
    // Sin rama de cambio importada: error claro.
    let destinos: Vec<serde_json::Value> = (0..50u8)
        .map(|i| {
            let a =
                quantic_wallet::address::encode("rqt", &quantic_primitives::Hash48([i + 1; 48]))
                    .unwrap();
            json!({ a: QTIC / 10 })
        })
        .collect();
    minar(&r, 5, &dir_pagador).await;
    for i in 0..60 {
        minar(&r, 1, &recep[i % 4]).await;
    }
    minar(&r, 100, &dir_pagador).await;
    let e = r
        .call("walletcreatefundedqpsbt", vec![json!(destinos)])
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("--rama-cambio"), "{e}");
    r.call("importaddresses", vec![doc(1), json!("cambio")])
        .await
        .unwrap();
    let cb = subsidy(10);
    assert_eq!(
        r.call("getbalance", vec![]).await.unwrap(),
        json!(60 * cb),
        "las 60 coinbase maduras"
    );

    // Tope de tamaño: 55 monedas no entran en 100 000 vB.
    let e = r
        .call(
            "walletcreatefundedqpsbt",
            vec![json!([{ recep[0].clone(): 55 * cb - QTIC }])],
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("100000 vB"), "{e}");

    // 50 destinos con la menor cantidad de entradas: una moneda alcanza.
    let v = r
        .call("walletcreatefundedqpsbt", vec![json!(destinos)])
        .await
        .unwrap();
    assert_eq!(v["inputs"], json!(1), "{v}");
    assert_eq!(v["changepos"], json!(50));
    assert_eq!(v["change_address"], json!(cambios[0]));
    let vs = v["vsize_estimated"].as_u64().unwrap();
    assert!(vs <= 100_000);
    let q = quantic_wallet::qpsbt::Qpsbt::from_hex(v["qpsbt"].as_str().unwrap(), p.magic).unwrap();
    assert!(
        q.inputs.iter().all(|i| i.path.is_some()),
        "con la ruta de cada entrada"
    );
    let f = ex.preparar_qpsbt(q, 100).unwrap();
    assert_eq!(f.salidas[50].2, Some(true), "el cambio es de la cartera");
    let tx = ex.firmar_qpsbt(&f).unwrap();
    let txid = r
        .call(
            "sendrawtransaction",
            vec![json!(hex::encode(quantic_primitives::Encodable::to_bytes(
                &tx
            )))],
        )
        .await
        .unwrap();
    minar(&r, 1, &dir_pagador).await;
    for n in [0, 17, 49] {
        let o = r
            .call("gettxout", vec![txid.clone(), json!(n)])
            .await
            .unwrap();
        assert_eq!(o["value"], json!(QTIC / 10));
    }
    let fee = v["fee"].as_u64().unwrap();
    assert_eq!(
        r.call("getbalance", vec![]).await.unwrap(),
        json!(60 * cb - 5 * QTIC - fee)
    );
    // La próxima usa otra dirección de cambio.
    let v2 = r
        .call(
            "walletcreatefundedqpsbt",
            vec![json!([{ recep[0].clone(): QTIC }])],
        )
        .await
        .unwrap();
    assert_eq!(v2["change_address"], json!(cambios[1]));

    // Consolidar: suma las monedas chicas hasta el tope de tamaño, sin pasarlo.
    let v3 = r
        .call(
            "walletcreatefundedqpsbt",
            vec![
                json!([{ recep[0].clone(): QTIC }]),
                json!({ "consolidar": true }),
            ],
        )
        .await
        .unwrap();
    let n3 = v3["inputs"].as_u64().unwrap();
    assert!(n3 > 40, "{v3}");
    assert!(v3["vsize_estimated"].as_u64().unwrap() <= 100_000, "{v3}");
    // Opciones desconocidas y tarifas bajo la mínima: error.
    for o in [json!({ "consolidad": true }), json!({ "feerate": 0 })] {
        assert!(
            r.call(
                "walletcreatefundedqpsbt",
                vec![json!([{ recep[0].clone(): QTIC }]), o]
            )
            .await
            .is_err()
        );
    }

    // enviar a 50 destinos desde la cartera de la CLI, en una sola tx.
    let ds: Vec<(String, u64)> = (0..50u8)
        .map(|i| {
            (
                quantic_wallet::address::encode("rqt", &quantic_primitives::Hash48([0x80 + i; 48]))
                    .unwrap(),
                QTIC / 5,
            )
        })
        .collect();
    let e = pagador.preparar_envio_varios(&r, &ds, None).await.unwrap();
    assert_eq!(e.monto, 10 * QTIC);
    assert_eq!(e.destinos.len(), 50);
    assert!(e.vsize <= cartera::MAX_VSIZE);
    assert_eq!(e.tx.outputs.len(), 51, "50 destinos y el cambio al final");
    let cambio_c = e.tx.outputs[50].commitment;
    assert!(
        pagador
            .direcciones()
            .iter()
            .any(|d| d.change && d.commitment == cambio_c),
        "el cambio va a una dirección de cambio de la cartera"
    );
    let t = cartera::enviar(&r, &e).await.unwrap();
    minar(&r, 1, &dir_pagador).await;
    let o = r.call("gettxout", vec![json!(t), json!(49)]).await.unwrap();
    assert_eq!(o["value"], json!(QTIC / 5));
}

/// POST JSON-RPC crudo con un `Authorization` dado. Devuelve (código HTTP, cuerpo).
fn post_crudo(puerto: u16, auth: &str, cuerpo: &str) -> (u16, String) {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(("127.0.0.1", puerto)).unwrap();
    write!(
        s,
        "POST / HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nAuthorization: {auth}\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{cuerpo}",
        cuerpo.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let code = out[9..12].parse().unwrap();
    (code, out.split("\r\n\r\n").nth(1).unwrap_or("").to_string())
}

fn basic(u: &str, p: &str) -> String {
    use base64::Engine;
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"))
    )
}

/// rpcauth en el nodo real: un usuario de solo lectura (lista de métodos) recibe 403 por
/// `sendrawtransaction`, también dentro de un lote; el operador sin lista y la cookie pueden
/// todo; una contraseña mala da 401. Un lote mixto responde cada petición en orden.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rpcauth_lista_de_metodos_y_lotes() {
    let lector = quantic_rpc::rpcauth_line("lector", "5a17", "clave-lector");
    let operador = quantic_rpc::rpcauth_line("operador", "0abc", "clave-operador");
    let nodo = arrancar_con(
        "rpcauth",
        &format!(
            "rpcauth = ['{lector}', '{operador}']\n\
             rpcwhitelist = ['lector:getblockchaininfo,getbestblockhash']"
        ),
    );
    let r = rpc(&nodo).await;
    let p = nodo.rpc_port;
    let info = r#"{"jsonrpc":"2.0","id":1,"method":"getblockchaininfo","params":[]}"#;
    let enviar = r#"{"jsonrpc":"2.0","id":2,"method":"sendrawtransaction","params":["00"]}"#;
    let (code, body) = post_crudo(p, &basic("lector", "clave-lector"), info);
    assert_eq!(code, 200, "{body}");
    assert!(body.contains("\"network\":\"Regtest\""), "{body}");
    assert_eq!(
        post_crudo(p, &basic("lector", "clave-lector"), enviar).0,
        403
    );
    let lote = format!("[{info},{enviar}]");
    assert_eq!(
        post_crudo(p, &basic("lector", "clave-lector"), &lote).0,
        403
    );
    assert_eq!(post_crudo(p, &basic("lector", "otra"), info).0, 401);
    // El operador no tiene lista: llega al nodo, que rechaza la tx mal formada.
    let (code, body) = post_crudo(p, &basic("operador", "clave-operador"), &lote);
    assert_eq!(code, 200, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v[0]["id"], 1);
    assert_eq!(v[0]["result"]["network"], "Regtest");
    assert_eq!(v[1]["id"], 2);
    assert!(v[1]["error"]["code"].is_i64(), "{body}");
    // La cookie sigue funcionando (la CLI la usa).
    assert!(r.call("getbestblockhash", vec![]).await.is_ok());
}

#[test]
fn rpcauth_mal_escrito_no_arranca() {
    for (cfg, msg) in [
        ("rpcauth = ['sin-hmac']", "rpcauth"),
        ("rpcauth = ['u:sal$00']", "64 caracteres"),
        (
            "rpcwhitelist = ['nadie:getbestblockhash']",
            "no está en rpcauth",
        ),
    ] {
        let dir = std::env::temp_dir().join(format!("quantic-rpcauth-mal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("q.toml");
        std::fs::write(
            &f,
            format!(
                "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{}'\n\
                 rpc_listen = '127.0.0.1:{}'\ndnsseed = false\nfixedseeds = false\n{cfg}\n",
                dir.join("datos").display(),
                puerto_libre(),
                puerto_libre()
            ),
        )
        .unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_quanticd"))
            .arg("--config")
            .arg(&f)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success(), "{cfg}");
        assert!(err.contains(msg), "{cfg}: {err}");
        assert!(
            !dir.join("datos").exists(),
            "falla antes de crear el directorio de datos"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Lado QTIC de un intercambio atómico con `htlc` (docs/intercambio-btc.md), en regtest:
/// Alicia (emisora) paga al HTLC; Bob (receptor) no puede cobrar hasta max_reorg_depth + 1
/// confirmaciones ni con la llave de otro; cobra con la preimagen y Alicia la extrae de su tx
/// (en la mempool y ya en un bloque). En otro HTLC, el reembolso se niega antes de `vence`, el
/// nodo rechaza una tx de reembolso adelantada, y a la altura `vence` se acepta.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn htlc_cobro_extraccion_y_reembolso() {
    use quantic_cli::htlc::{self, Htlc, Rama};
    let nodo = arrancar("htlc");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let mut alicia = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let dir_alicia = alicia.texto(&alicia.direcciones()[0]).unwrap();
    let bob_dir = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let dir_bob = bob_dir.texto(&bob_dir.direcciones()[0]).unwrap();
    let wa = quantic_wallet::Wallet::from_mnemonic(FRASE_1, "").unwrap();
    let wb = quantic_wallet::Wallet::from_mnemonic(FRASE_2, "").unwrap();
    let ka = htlc::llave_de_cartera(&wa, &p, 1, false, 0).unwrap();
    let kb = htlc::llave_de_cartera(&wb, &p, 1, false, 0).unwrap();
    minar(&r, 105, &dir_alicia).await;

    let pre = [0x42u8; 32];
    let hash = hex::encode(quantic_crypto::hash::sha256(&pre));
    let punta = htlc::punta(&r).await.unwrap();
    assert!(htlc::comprobar_vence(&p, (punta + 20) as u32, punta).is_err());
    let h = Htlc::new(
        &hash,
        punta + 60,
        &htlc::llave(&kb.hybrid.public()),
        &htlc::llave(&ka.hybrid.public()),
    )
    .unwrap();
    let addr = h.direccion(&p).unwrap();

    // Alicia paga al HTLC con su cartera de siempre.
    let pagar = async |alicia: &mut Cartera| {
        let e = alicia
            .preparar_envio(&r, &addr, 2 * QTIC, None)
            .await
            .unwrap();
        let t = cartera::enviar(&r, &e).await.unwrap();
        let n =
            e.tx.outputs
                .iter()
                .position(|o| o.commitment == h.compromiso().unwrap())
                .unwrap();
        htlc::outpoint(&format!("{t}:{n}")).unwrap()
    };
    let utxo = pagar(&mut alicia).await;
    minar(&r, 1, &dir_alicia).await;

    // Con 1 confirmación, cobrar (que publica la preimagen) se niega.
    let e = htlc::preparar(
        &r,
        &p,
        &h,
        &Rama::Cobro(pre),
        utxo,
        &dir_bob,
        None,
        &kb.hybrid,
    )
    .await
    .err()
    .unwrap()
    .to_string();
    assert!(e.contains("confirmaciones"), "{e}");
    // Reembolsar antes de vencer, también.
    let e = htlc::preparar(
        &r,
        &p,
        &h,
        &Rama::Reembolso,
        utxo,
        &dir_alicia,
        None,
        &ka.hybrid,
    )
    .await
    .err()
    .unwrap()
    .to_string();
    assert!(e.contains("faltan"), "{e}");
    minar(&r, 20, &dir_alicia).await;
    // La llave de Alicia no cobra; una preimagen equivocada tampoco.
    assert!(
        htlc::preparar(
            &r,
            &p,
            &h,
            &Rama::Cobro(pre),
            utxo,
            &dir_bob,
            None,
            &ka.hybrid
        )
        .await
        .is_err()
    );
    assert!(
        htlc::preparar(
            &r,
            &p,
            &h,
            &Rama::Cobro([1; 32]),
            utxo,
            &dir_bob,
            None,
            &kb.hybrid
        )
        .await
        .is_err()
    );
    let g = htlc::preparar(
        &r,
        &p,
        &h,
        &Rama::Cobro(pre),
        utxo,
        &dir_bob,
        None,
        &kb.hybrid,
    )
    .await
    .unwrap();
    assert!(g.aviso.is_none());
    let txid = htlc::enviar(&r, &g).await.unwrap();
    // Alicia saca la preimagen de la mempool...
    assert_eq!(htlc::extraer(&r, &h, &txid, None).await.unwrap(), pre);
    minar(&r, 1, &dir_alicia).await;
    // ... o del bloque (sin txindex hace falta el bloque).
    assert!(htlc::extraer(&r, &h, &txid, None).await.is_err());
    let bloque = r.call("getbestblockhash", vec![]).await.unwrap();
    assert_eq!(
        htlc::extraer(&r, &h, &txid, bloque.as_str()).await.unwrap(),
        pre
    );
    let o = r
        .call("gettxout", vec![json!(txid), json!(0)])
        .await
        .unwrap();
    assert_eq!(o["value"], json!(2 * QTIC - g.tarifa));
    // La salida ya gastada no se vuelve a gastar.
    assert!(
        htlc::preparar(
            &r,
            &p,
            &h,
            &Rama::Reembolso,
            utxo,
            &dir_alicia,
            None,
            &ka.hybrid
        )
        .await
        .is_err()
    );

    // Otro HTLC (mismo H, vence antes) que Bob nunca cobra: vuelve a Alicia.
    let punta = htlc::punta(&r).await.unwrap();
    let h2 = Htlc::new(
        &hash,
        punta + 25,
        &htlc::llave(&kb.hybrid.public()),
        &htlc::llave(&ka.hybrid.public()),
    )
    .unwrap();
    let addr2 = h2.direccion(&p).unwrap();
    let e = alicia.preparar_envio(&r, &addr2, QTIC, None).await.unwrap();
    let t = cartera::enviar(&r, &e).await.unwrap();
    let n =
        e.tx.outputs
            .iter()
            .position(|o| o.commitment == h2.compromiso().unwrap())
            .unwrap();
    let utxo2 = htlc::outpoint(&format!("{t}:{n}")).unwrap();
    minar(&r, 1, &dir_alicia).await;
    // Una tx de reembolso firmada antes de tiempo: el nodo la rechaza (no final).
    let adelantada = h2
        .gastar(
            &Rama::Reembolso,
            utxo2,
            QTIC,
            quantic_cli::cartera::decodificar_destino(&p, &dir_alicia).unwrap(),
            10,
            &ka.hybrid,
        )
        .unwrap();
    assert!(
        r.call(
            "sendrawtransaction",
            vec![json!(hex::encode(quantic_primitives::Encodable::to_bytes(
                &adelantada
            )))]
        )
        .await
        .is_err()
    );
    let falta = h2.vence as u64 - htlc::punta(&r).await.unwrap();
    minar(&r, falta - 1, &dir_alicia).await;
    assert!(
        htlc::preparar(
            &r,
            &p,
            &h2,
            &Rama::Reembolso,
            utxo2,
            &dir_alicia,
            None,
            &ka.hybrid
        )
        .await
        .is_err(),
        "una altura antes de vencer"
    );
    minar(&r, 1, &dir_alicia).await;
    // Al vencer, Bob todavía podría cobrar: se le avisa.
    let gb = htlc::preparar(
        &r,
        &p,
        &h2,
        &Rama::Cobro(pre),
        utxo2,
        &dir_bob,
        None,
        &kb.hybrid,
    )
    .await
    .unwrap();
    assert!(gb.aviso.unwrap().contains("venció"));
    let g2 = htlc::preparar(
        &r,
        &p,
        &h2,
        &Rama::Reembolso,
        utxo2,
        &dir_alicia,
        None,
        &ka.hybrid,
    )
    .await
    .unwrap();
    assert_eq!(g2.tx.lock_time, h2.vence);
    let t2 = htlc::enviar(&r, &g2).await.unwrap();
    minar(&r, 1, &dir_alicia).await;
    let o = r.call("gettxout", vec![json!(t2), json!(0)]).await.unwrap();
    assert_eq!(o["value"], json!(QTIC - g2.tarifa));
    // El reembolso no publica ninguna preimagen.
    let b = r.call("getbestblockhash", vec![]).await.unwrap();
    assert!(htlc::extraer(&r, &h2, &t2, b.as_str()).await.is_err());
}

/// QIP-0003 de punta a punta: la cartera publica la raíz de un lote L2 (extensión 0x0002 de
/// 32 B en una tx de versión 2), el nodo la acepta en la mempool y la mina, y
/// `getrawtransaction` la muestra antes y después de confirmar.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn compromiso_l2_publicar_y_leer() {
    let nodo = arrancar("compromiso-l2");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let mut alicia = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let dir_alicia = alicia.texto(&alicia.direcciones()[0]).unwrap();
    let bob = Cartera::new(p.clone(), FRASE_2, "", 0).unwrap();
    let dir_bob = bob.texto(&bob.direcciones()[0]).unwrap();
    minar(&r, 101, &dir_alicia).await;

    let raiz = [0xC3u8; 32];
    let e = alicia
        .preparar_envio_con_compromiso_l2(&r, &[(dir_bob, QTIC)], raiz, None)
        .await
        .unwrap();
    assert_eq!(e.tx.version, 2);
    assert_eq!(e.compromiso_l2, Some(raiz));
    // Sin descuento: la tarifa cubre los 36 vB de la extensión como cualquier otro byte.
    assert!(
        e.tarifa >= e.vsize * e.tasa,
        "{} < {} · {}",
        e.tarifa,
        e.vsize,
        e.tasa
    );
    let txid = cartera::enviar(&r, &e).await.unwrap();

    let ver = |v: &serde_json::Value| {
        assert_eq!(v["version"], 2, "{v}");
        assert_eq!(
            v["extensions"],
            json!([{ "kind": 2, "data": hex::encode(raiz) }]),
            "{v}"
        );
    };
    let v = r
        .call("getrawtransaction", vec![json!(txid), json!(true)])
        .await
        .unwrap();
    ver(&v);
    assert_eq!(v["in_mempool"], true);

    minar(&r, 1, &dir_alicia).await;
    let punta = r.call("getbestblockhash", vec![]).await.unwrap();
    let v = r
        .call(
            "getrawtransaction",
            vec![json!(txid), json!(true), punta.clone()],
        )
        .await
        .unwrap();
    ver(&v);
    assert_eq!(v["confirmations"], 1);
    assert_eq!(v["blockhash"], punta);
    // Los bytes crudos traen la raíz tal cual.
    let crudo = r
        .call("getrawtransaction", vec![json!(txid), json!(false), punta])
        .await
        .unwrap();
    assert!(crudo.as_str().unwrap().contains(&hex::encode(raiz)));
}

/// Demo de QIP-0003 (`docs/l2/diseno-encabezado-lote.md`): dos lotes encadenados. Arma cada
/// encabezado, calcula su raíz, la publica, la mina, la lee por RPC desde el bloque y la compara
/// byte a byte con la recalculada.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn demo_lote_l2_publicado_y_verificado() {
    use quantic_testkit::lote_l2::{EncabezadoLote, lote_de_prueba};
    let nodo = arrancar("lote-l2");
    let r = rpc(&nodo).await;
    let p = ChainParams::regtest();
    let mut operador = Cartera::new(p.clone(), FRASE_1, "", 0).unwrap();
    let dir = operador.texto(&operador.direcciones()[0]).unwrap();
    minar(&r, 101, &dir).await;

    let lote0 = EncabezadoLote {
        numero: 0,
        anterior: [0; 32],
        ..lote_de_prueba()
    };
    let lote1 = EncabezadoLote {
        numero: 1,
        anterior: lote0.raiz(),
        ..lote_de_prueba()
    };
    let mut leidas: Vec<[u8; 32]> = Vec::new();
    for lote in [&lote0, &lote1] {
        let e = operador
            .preparar_envio_con_compromiso_l2(&r, &[(dir.clone(), QTIC)], lote.raiz(), None)
            .await
            .unwrap();
        let txid = cartera::enviar(&r, &e).await.unwrap();
        minar(&r, 1, &dir).await;
        let bloque = r.call("getbestblockhash", vec![]).await.unwrap();
        let v = r
            .call("getrawtransaction", vec![json!(txid), json!(true), bloque])
            .await
            .unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["confirmations"], 1);
        let exts = v["extensions"].as_array().unwrap();
        assert_eq!(exts.len(), 1);
        assert_eq!(exts[0]["kind"], 2);
        let datos = hex::decode(exts[0]["data"].as_str().unwrap()).unwrap();
        assert_eq!(datos.as_slice(), lote.raiz().as_slice());
        leidas.push(datos.try_into().unwrap());
    }
    // Lo leído de la cadena alcanza para comprobar el encadenado, y un encabezado alterado no
    // corresponde a la raíz publicada.
    assert_eq!(lote1.anterior, leidas[0]);
    let mut falso = lote1.clone();
    falso.raiz_estado.0[0] ^= 1;
    assert_ne!(falso.raiz(), leidas[1]);
}
