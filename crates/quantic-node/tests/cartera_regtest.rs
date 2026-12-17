//! Cartera de `quantic-cli` de punta a punta contra un `quanticd` regtest real (solo en
//! 127.0.0.1, puertos efímeros, carpeta temporal): minar, esperar la madurez de la coinbase,
//! enviar, confirmar y revisar saldo e historial de las dos carteras.
//!
//! El reinicio con la cadena en disco (RocksDB) lo prueba `scripts/regtest-4-nodos.sh`: sin
//! `production` la cadena vive en memoria.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    net::TcpListener,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use quantic_cli::{
    cartera::{self, Cartera},
    rpc::Rpc,
};
use quantic_consensus::{ChainParams, emission::subsidy};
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
}

impl Drop for Nodo {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn puerto_libre() -> u16 {
    loop {
        let p = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        // Ni los puertos de otra red (que el nodo rechaza).
        if ![9733, 9734, 19733, 19734, 29733, 29734].contains(&p) {
            return p;
        }
    }
}

fn arrancar(nombre: &str) -> Nodo {
    let dir = std::env::temp_dir().join(format!("quantic-cartera-{nombre}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (p2p, rpc_port) = (puerto_libre(), puerto_libre());
    let cfg = dir.join("q.toml");
    std::fs::write(
        &cfg,
        format!(
            "network = 'regtest'\ndatadir = '{}'\nlisten = '127.0.0.1:{p2p}'\n\
             rpc_listen = '127.0.0.1:{rpc_port}'\ndnsseed = false\nfixedseeds = false\n",
            dir.join("datos").display()
        ),
    )
    .unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_quanticd"))
        .arg("--config")
        .arg(&cfg)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Nodo {
        child,
        dir,
        rpc_port,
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
