//! Particiones y reorganizaciones en una red regtest de 4 `quanticd` reales (127.0.0.1, carpeta
//! temporal). El arnés está en `quantic_testkit::red`; ver `docs/regtest.md`.
//!
//! La regla de la rama oculta pide el doble de trabajo si la otra rama se vio más de 120 s
//! después: cada partición dura mucho menos.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};

use quantic_cli::cartera::{self, Cartera};
use quantic_consensus::ChainParams;
use quantic_testkit::red::{INTENTOS_PUERTO, NODOS, Nodo, Red, dice_puerto_ocupado, puerto_libre};
use serde_json::{Value, json};

/// Frases de PRUEBA (vectores públicos de BIP-39): nunca con fondos reales.
const FRASE_1: &str = quantic_testkit::TEST_MNEMONIC;
const FRASE_2: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo \
                       zoo zoo zoo zoo zoo vote";
const QTIC: u64 = 100_000_000;
const TODOS: [usize; NODOS] = [0, 1, 2, 3];
const CLAVE: &str = "PRUEBA-NO-USAR";

async fn red(nombre: &str, extra: &str) -> Red {
    Red::arrancar(env!("CARGO_BIN_EXE_quanticd"), nombre, extra).await
}

fn cartera(frase: &str) -> Cartera {
    Cartera::new(ChainParams::regtest(), frase, "", 0).unwrap()
}

fn direccion(c: &Cartera, i: usize) -> String {
    c.texto(&c.direcciones()[i]).unwrap()
}

/// La salida `txid:vout`, contando la mempool; `null` si no existe o está gastada.
async fn salida(n: &Nodo, txid: &str, vout: usize) -> Value {
    n.rpc("gettxout", vec![json!(txid), json!(vout)]).await
}

/// Las puntas que no son la activa, como (estado, largo de la rama).
async fn otras_ramas(n: &Nodo) -> Vec<(String, u64)> {
    let v = n.rpc("getchaintips", vec![]).await;
    v.as_array()
        .unwrap()
        .iter()
        .filter(|t| t["status"] != json!("active"))
        .map(|t| {
            let estado = t["status"].as_str().unwrap().to_string();
            (estado, t["branchlen"].as_u64().unwrap())
        })
        .collect()
}

/// (a) Dos cadenas de distinto trabajo: al unir, los 4 van a la de más trabajo, y las tx de la
/// cadena perdida vuelven a la mempool y se confirman en la nueva.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "lenta: 4 nodos; la corre el trabajo pruebas-red de CI"]
async fn al_unir_gana_el_trabajo_y_las_tx_vuelven_a_la_mempool() {
    let red = red("trabajo", "").await;
    let n = &red.nodos;
    let (mut w1, mut w2) = (cartera(FRASE_1), cartera(FRASE_2));
    let (a1, a2) = (direccion(&w1, 0), direccion(&w2, 0));
    red.minar(0, 105, &a1, &TODOS).await;

    red.partir().await;
    // Grupo {n0, n1}: dos tx, cada una en su bloque, y 3 bloques en total.
    w1.historial(&n[0].rpc).await.unwrap();
    let mut txids = Vec::new();
    for monto in [QTIC, 2 * QTIC] {
        let e = w1
            .preparar_envio(&n[0].rpc, &a2, monto, None)
            .await
            .unwrap();
        txids.push(cartera::enviar(&n[0].rpc, &e).await.unwrap());
        red.minar(0, 1, &a1, &[0, 1]).await;
    }
    let perdida = red.minar(0, 1, &a1, &[0, 1]).await;
    // Grupo {n2, n3}: 5 bloques sin ellas.
    let ganadora = red.minar(2, 5, &a2, &[2, 3]).await;
    assert_ne!(perdida, ganadora);
    assert_eq!(n[0].punta().await, perdida, "la red no estaba partida");
    for t in &txids {
        assert!(!salida(&n[0], t, 0).await.is_null());
        assert!(salida(&n[2], t, 0).await.is_null());
    }

    red.unir().await;
    red.esperar_punta(&TODOS, &ganadora).await;
    for x in &n[..2] {
        assert_eq!(otras_ramas(x).await, [("valid-fork".to_string(), 3)]);
        let mut mp: Vec<String> =
            serde_json::from_value(x.rpc("getrawmempool", vec![]).await).unwrap();
        mp.sort();
        let mut esperadas = txids.clone();
        esperadas.sort();
        assert_eq!(mp, esperadas, "las dos tx vuelven a la mempool");
    }
    for x in n {
        assert_eq!(x.rpc("getsafemode", vec![]).await, json!(false));
    }

    // Siguen siendo válidas: entran en el próximo bloque y los 4 las ven confirmadas.
    red.minar(0, 1, &a1, &TODOS).await;
    w2.historial(&n[0].rpc).await.unwrap();
    for x in n {
        assert_eq!(x.rpc("getrawmempool", vec![]).await, json!([]));
        for t in &txids {
            assert_eq!(salida(x, t, 0).await["confirmations"], json!(1));
        }
        let s = cartera::saldo(&w2.monedas(&x.rpc).await.unwrap());
        assert_eq!((s.confirmado, s.sin_confirmar), (3 * QTIC, 0));
    }
}

/// (b) Deshacer exactamente `max_reorg_depth` bloques se acepta.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "lenta: 4 nodos; la corre el trabajo pruebas-red de CI"]
async fn reorg_de_max_reorg_depth_se_acepta() {
    let max = ChainParams::regtest().max_reorg_depth;
    let red = red("limite", "").await;
    let (a1, a2) = (
        direccion(&cartera(FRASE_1), 0),
        direccion(&cartera(FRASE_2), 0),
    );
    red.minar(0, 3, &a1, &TODOS).await;
    red.partir().await;
    red.minar(0, max, &a1, &[0, 1]).await;
    let ganadora = red.minar(2, max + 1, &a2, &[2, 3]).await;
    red.unir().await;
    red.esperar_punta(&TODOS, &ganadora).await;
    for (i, x) in red.nodos.iter().enumerate() {
        assert_eq!(x.rpc("getsafemode", vec![]).await, json!(false), "n{i}");
    }
    for x in &red.nodos[..2] {
        assert_eq!(otras_ramas(x).await, [("valid-fork".to_string(), max)]);
    }
}

/// `monitoreo/exportador.py`, que se mata al soltarlo.
struct Exportador(Child);

impl Drop for Exportador {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Corre el exportador contra `n` y devuelve el valor de la métrica `nombre`.
fn metrica(n: &Nodo, nombre: &str) -> String {
    use std::io::{Read, Write};
    let raiz = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let clave = std::env::temp_dir().join(format!("quantic-red-clave-{}", std::process::id()));
    std::fs::write(&clave, CLAVE).unwrap();
    // El puerto del exportador se elige antes de que lo abra: si otro proceso lo tomó en el
    // medio, se vuelve a intentar con otro, solo ante ese error (como en el arnés).
    let mut ultimo = String::new();
    let mut arrancado = None;
    for _ in 0..INTENTOS_PUERTO {
        let puerto = puerto_libre();
        let mut e = Exportador(
            Command::new("python3")
                .args(["-I", &format!("{raiz}/monitoreo/exportador.py")])
                .args(["--rpc", &format!("127.0.0.1:{}", n.rpc_port)])
                .args(["--usuario", "monitoreo", "--contrasena-archivo"])
                .arg(&clave)
                .args(["--escuchar", &format!("127.0.0.1:{puerto}")])
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut err = BufReader::new(e.0.stderr.take().unwrap());
        let mut linea = String::new();
        err.read_line(&mut linea).unwrap();
        if linea.contains("/metrics") {
            arrancado = Some((e, puerto));
            break;
        }
        // No arrancó: lo que escribió hasta terminar dice por qué. Si sigue vivo, se mata.
        let inicio = std::time::Instant::now();
        while e.0.try_wait().unwrap().is_none()
            && inicio.elapsed() < std::time::Duration::from_secs(10)
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = e.0.kill();
        let mut resto = String::new();
        let _ = err.read_to_string(&mut resto);
        let todo = linea + &resto;
        assert!(dice_puerto_ocupado(&todo), "{todo}");
        ultimo = todo;
    }
    // `_e` vive hasta el final: al soltarlo se mata el exportador.
    let Some((_e, puerto)) = arrancado else {
        panic!("puerto ocupado en los {INTENTOS_PUERTO} intentos:\n{ultimo}");
    };
    let mut s = std::net::TcpStream::connect(("127.0.0.1", puerto)).unwrap();
    s.write_all(b"GET /metrics HTTP/1.0\r\n\r\n").unwrap();
    let mut t = String::new();
    s.read_to_string(&mut t).unwrap();
    let _ = std::fs::remove_file(&clave);
    t.lines()
        .find_map(|l| l.strip_prefix(&format!("{nombre} ")))
        .unwrap_or_else(|| panic!("sin {nombre}: {t}"))
        .to_string()
}

/// (c) Un bloque más que el límite: no se deshace nada, el nodo entra en modo seguro y el
/// exportador publica el valor que dispara la alerta `QuanticModoSeguro`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "lenta: 4 nodos; la corre el trabajo pruebas-red de CI"]
async fn un_bloque_mas_que_el_limite_activa_modo_seguro_y_alerta() {
    let max = ChainParams::regtest().max_reorg_depth;
    let auth = quantic_rpc::rpcauth_line("monitoreo", "sal0", CLAVE);
    let red = red(
        "seguro",
        &format!(
            "rpcauth = ['{auth}']\nrpcwhitelist = ['monitoreo:getblockchaininfo,getmempoolinfo,\
             getconnectioncount,getblockheader,getblock,getblockhash']"
        ),
    )
    .await;
    let n = &red.nodos;
    let (a1, a2) = (
        direccion(&cartera(FRASE_1), 0),
        direccion(&cartera(FRASE_2), 0),
    );
    red.minar(0, 3, &a1, &TODOS).await;
    red.partir().await;
    let corta = red.minar(0, max + 1, &a1, &[0, 1]).await;
    let larga = red.minar(2, max + 2, &a2, &[2, 3]).await;
    assert_eq!(metrica(&n[0], "quantic_safe_mode"), "0.0");

    red.unir().await;
    quantic_testkit::red::esperar("modo seguro en n0 y n1", async || {
        n[0].rpc("getsafemode", vec![]).await != json!(false)
            && n[1].rpc("getsafemode", vec![]).await != json!(false)
    })
    .await;
    // Más trabajo en la otra rama no cambia nada: sigue sin deshacer.
    let larga2 = red.minar(2, 3, &a2, &[2, 3]).await;
    assert_ne!(larga, larga2);
    quantic_testkit::red::esperar("n0 y n1 conocen la punta nueva", async || {
        for x in &n[..2] {
            if x.rpc("getsafemode", vec![]).await["candidate"] != json!(larga2) {
                return false;
            }
        }
        true
    })
    .await;
    for x in &n[..2] {
        let s = x.rpc("getsafemode", vec![]).await;
        assert_eq!(s["depth"], json!(max + 1));
        assert_eq!(s["fork_height"], json!(3));
        assert_eq!(x.punta().await, corta, "deshizo más de {max} bloques");
        assert_eq!(metrica(x, "quantic_safe_mode"), "1.0");
    }
    for x in &n[2..] {
        assert_eq!(x.rpc("getsafemode", vec![]).await, json!(false));
        assert_eq!(x.punta().await, larga2);
        assert_eq!(metrica(x, "quantic_safe_mode"), "0.0");
    }
    // La alerta se dispara con ese valor (promtool prueba la regla en `integration`).
    let reglas = include_str!("../../../monitoreo/prometheus/alertas.yml");
    let regla = reglas.split("- alert: ").find(|r| {
        r.starts_with("QuanticModoSeguro\n") && r.contains("expr: quantic_safe_mode == 1\n")
    });
    assert!(regla.is_some(), "cambió la regla QuanticModoSeguro");
}

/// (d) Doble gasto: la misma moneda se gasta en las dos cadenas. Al unir solo existe el gasto de
/// la ganadora; el de la perdida, y lo que dependía de él, no queda en el UTXO ni en la mempool
/// de ningún nodo, ni vuelve a entrar.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "lenta: 4 nodos; la corre el trabajo pruebas-red de CI"]
async fn el_doble_gasto_de_la_cadena_perdida_no_queda_en_el_utxo() {
    let red = red("doble", "").await;
    let n = &red.nodos;
    let (mut w1, mut w2) = (cartera(FRASE_1), cartera(FRASE_2));
    let a1 = direccion(&w1, 0);
    let (victima, propia, tercero) = (direccion(&w2, 0), direccion(&w1, 1), direccion(&w2, 1));
    red.minar(0, 101, &a1, &TODOS).await;
    w1.historial(&n[0].rpc).await.unwrap();

    red.partir().await;
    // Cadena perdida: pago a la víctima, que además ya gastó lo recibido.
    let pago = w1
        .preparar_envio(&n[0].rpc, &victima, 3 * QTIC, None)
        .await
        .unwrap();
    let id_pago = cartera::enviar(&n[0].rpc, &pago).await.unwrap();
    red.minar(0, 1, &a1, &[0, 1]).await;
    w2.historial(&n[0].rpc).await.unwrap();
    let hijo = w2
        .preparar_envio(&n[0].rpc, &tercero, QTIC, None)
        .await
        .unwrap();
    let id_hijo = cartera::enviar(&n[0].rpc, &hijo).await.unwrap();
    red.minar(0, 2, &a1, &[0, 1]).await;
    assert!(!salida(&n[0], &id_hijo, 0).await.is_null());

    // Cadena ganadora: la misma moneda vuelve a su dueño.
    let robo = w1
        .preparar_envio(&n[2].rpc, &propia, 2 * QTIC, None)
        .await
        .unwrap();
    assert_eq!(pago.tx.inputs.len(), 1);
    assert_eq!(pago.tx.inputs[0].prevout, robo.tx.inputs[0].prevout);
    let id_robo = cartera::enviar(&n[2].rpc, &robo).await.unwrap();
    assert_ne!(id_pago, id_robo);
    let ganadora = red.minar(2, 5, &a1, &[2, 3]).await;

    red.unir().await;
    red.esperar_punta(&TODOS, &ganadora).await;
    // Antes y después de otro bloque, minado por un nodo que tuvo la cadena perdida.
    for vuelta in 0..2 {
        for (i, x) in n.iter().enumerate() {
            let donde = format!("n{i}, vuelta {vuelta}");
            for (id, e) in [(&id_pago, &pago), (&id_hijo, &hijo)] {
                for v in 0..e.tx.outputs.len() {
                    assert!(salida(x, id, v).await.is_null(), "{donde}: {id}:{v}");
                }
            }
            assert!(!salida(x, &id_robo, 0).await.is_null(), "{donde}");
            assert_eq!(x.rpc("getrawmempool", vec![]).await, json!([]), "{donde}");
            assert!(w2.monedas(&x.rpc).await.unwrap().is_empty(), "{donde}");
            assert!(
                cartera::enviar(&x.rpc, &pago).await.is_err(),
                "{donde}: aceptó otra vez el pago perdido"
            );
        }
        if vuelta == 0 {
            red.minar(0, 1, &a1, &TODOS).await;
        }
    }
}
