//! Puntos de entrada para `cargo fuzz` (feature `fuzzing`, solo la usa `fuzz/`). No son API:
//! cada función recibe bytes arbitrarios, los procesa como lo haría el servicio y comprueba lo
//! que no puede pasar nunca. Un fallo de una comprobación es un `panic!`, que el fuzzer anota.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use std::{path::Path, sync::OnceLock};

use quantic_consensus::ChainParams;
use quantic_l2_federada::{
    codigo,
    puente::{Hechos, Parametros, Puente},
};
use quantic_primitives::{Decodable, Encodable, Hash48, OutPoint, Transaction, TxOut};
use serde_json::Value;

use crate::{autenticacion as aut, disco::Disco, llave_de_prueba, miembro};

pub use crate::miembro::fuzz::{firmados, firmados_abre, pide_firma};

/// Un mensaje entre coordinador y miembro: la autenticación de pedidos y respuestas, un pedido
/// de firma, una respuesta con firma y el aviso de lote publicado.
pub fn mensajes(data: &[u8]) {
    let Some((&tipo, resto)) = data.split_first() else {
        return;
    };
    match tipo % 4 {
        0 => autenticacion(resto),
        1 => pide_firma(resto),
        2 => {
            // Lo que hace el coordinador con una respuesta 200 de `/firmar`.
            let v: Value = serde_json::from_slice(resto).unwrap_or(Value::Null);
            if let Ok(f) = serde_json::from_value::<miembro::Firma>(v) {
                let partes: Result<Vec<_>, _> = f.partes.iter().map(hex::decode).collect();
                if let Ok(p) = partes {
                    assert!(p.iter().map(Vec::len).sum::<usize>() <= resto.len());
                }
            }
        }
        _ => {
            // `/publicado`: hexadecimal con una publicación.
            let Ok(b) = hex::decode(String::from_utf8_lossy(resto).trim()) else {
                return;
            };
            if let Ok(p) = codigo::publicacion_de_bytes(&b) {
                assert_eq!(codigo::publicacion_a_bytes(&p), b);
            }
        }
    }
}

/// La cabecera de autenticación, con una clave fija. Lo que se firmó para un cuerpo vale solo
/// para ese cuerpo, esa ruta y ese método; una cabecera arbitraria no pasa (salvo que sea la
/// buena).
fn autenticacion(data: &[u8]) {
    const CLAVE: &[u8] = b"PRUEBA-NO-USAR-fuzz";
    const HORA: u64 = 1_800_000_000;
    let (cab, cuerpo) = match data.iter().position(|b| *b == b'\n') {
        Some(i) => (&data[..i], &data[i + 1..]),
        None => (data, &[][..]),
    };
    let cab = String::from_utf8_lossy(cab);
    let buena = aut::pedido(CLAVE, "POST", "/firmar", HORA, cuerpo);
    let r = aut::comprobar_pedido(CLAVE, "POST", "/firmar", cuerpo, Some(&cab), HORA);
    if r.is_ok() {
        // Solo pasa la que coincide con la buena en hora y MAC (mayúsculas o minúsculas).
        assert_eq!(
            cab.to_ascii_lowercase(),
            buena.to_ascii_lowercase(),
            "MAC aceptada"
        );
    }
    let mac = aut::comprobar_pedido(CLAVE, "POST", "/firmar", cuerpo, Some(&buena), HORA)
        .expect("la buena vale");
    assert!(
        aut::comprobar_pedido(CLAVE, "POST", "/publicado", cuerpo, Some(&buena), HORA).is_err()
    );
    assert!(aut::comprobar_pedido(CLAVE, "GET", "/firmar", cuerpo, Some(&buena), HORA).is_err());
    let mut otro = cuerpo.to_vec();
    otro.push(0);
    assert!(aut::comprobar_pedido(CLAVE, "POST", "/firmar", &otro, Some(&buena), HORA).is_err());
    // La respuesta: la que se firma para este pedido vale; una arbitraria, no.
    let resp = aut::respuesta(CLAVE, &mac, 200, cuerpo);
    assert!(aut::comprobar_respuesta(CLAVE, &mac, 200, cuerpo, Some(&resp)).is_ok());
    assert!(aut::comprobar_respuesta(CLAVE, &mac, 409, cuerpo, Some(&resp)).is_err());
    if aut::comprobar_respuesta(CLAVE, &mac, 200, cuerpo, Some(&cab)).is_ok() {
        assert_eq!(
            cab.to_ascii_lowercase(),
            resp.to_ascii_lowercase(),
            "respuesta aceptada"
        );
    }
    let _ = aut::mac_de(&cab);
}

/// `propuesta.json`, como la lee el coordinador al arrancar: si se decodifica, cada campo se
/// decodifica como al volver a pedirla, sin pánico ni reservas mayores que la entrada.
pub fn propuesta(data: &[u8]) {
    let Ok(p) = serde_json::from_slice::<miembro::PideFirma>(data) else {
        return;
    };
    for t in &p.txs {
        if let Some(f) = hex::decode(t)
            .ok()
            .and_then(|b| codigo::firmada_de_bytes(&b).ok())
        {
            assert_eq!(
                hex::encode(codigo::firmada_a_bytes(&f)),
                t.to_ascii_lowercase()
            );
        }
    }
    for d in &p.barrer {
        let _ = crate::outpoint(&d.origen);
        let _ = crate::h48(&d.cuenta);
    }
    if let Some(t) = hex::decode(&p.tx)
        .ok()
        .and_then(|b| Transaction::from_bytes(&b).ok())
    {
        assert!(t.to_bytes().len() <= data.len());
    }
}

/// `pendientes.reg` arbitrario: si se lee, lo leído se vuelve a guardar y se lee igual, y una
/// pendiente añadida se lee al final.
pub fn pendientes(dir: &Path, data: &[u8]) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let d = Disco::abrir(dir).unwrap();
    std::fs::write(dir.join("pendientes.reg"), data).unwrap();
    let Ok(v) = d.pendientes() else {
        return;
    };
    assert!(v.len() <= data.len());
    // Se vuelve a abrir, como tras un reinicio: el primero suelta antes la carpeta.
    drop(d);
    let d = Disco::abrir(dir).unwrap();
    d.guardar_pendientes(&v).unwrap();
    let otra = d.pendientes().unwrap();
    assert_eq!(otra.len(), v.len());
    for (a, b) in v.iter().zip(&otra) {
        assert_eq!(codigo::firmada_a_bytes(a), codigo::firmada_a_bytes(b));
    }
    if let Some(t) = v.first() {
        d.anadir_pendiente(t).unwrap();
        assert_eq!(d.pendientes().unwrap().len(), v.len() + 1);
    }
}

/// Los hechos de una cadena en la que todo está confirmado y nada existe sin gastar.
struct Todo;

impl Hechos for Todo {
    fn confirmaciones(&self, _: &Hash48) -> Option<u32> {
        Some(1_000)
    }
    fn sin_gastar(&self, _: &OutPoint) -> Option<(TxOut, u32)> {
        None
    }
    fn salida(&self, _: &OutPoint) -> Option<TxOut> {
        None
    }
}

fn puente() -> &'static Puente {
    static P: OnceLock<Puente> = OnceLock::new();
    P.get_or_init(|| {
        let llave = |n: u8| llave_de_prueba(&[n; 32]).unwrap().public();
        let params = Parametros {
            federacion: (1..=15).map(llave).collect(),
            k: 11,
            consejo: (101..=107).map(llave).collect(),
            k_consejo: 5,
            t_r: 40,
            t_d: 60,
            c_dep: 30,
            cuenta_tarifas: Hash48([250; 48]),
        };
        let inicial = OutPoint {
            txid: Hash48([7; 48]),
            vout: 0,
        };
        Puente::nuevo(params, ChainParams::regtest(), (inicial, 100_000_000)).unwrap()
    })
}

/// La respuesta de una fuente a un espejo (`GET /lote/0`): el espejo saca el lote del campo
/// `hex` y lo verifica antes de guardarlo. Nunca entra en pánico, y un lote que no se aplica no
/// cambia el puente.
pub fn espejo(data: &[u8]) {
    let v: Value = serde_json::from_slice(data).unwrap_or(Value::Null);
    let b = v["hex"]
        .as_str()
        .and_then(|h| hex::decode(h).ok())
        .unwrap_or_default();
    let Ok(p) = codigo::publicacion_de_bytes(&b) else {
        return;
    };
    if p.lote.encabezado.numero != 0 {
        return;
    }
    let mut nuevo = puente().clone();
    if nuevo.reaplicar(&p, &Todo).is_ok() {
        assert!(u128::from(nuevo.vigente().1) >= nuevo.deuda());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quantic_l2_federada::tx::Firmada;

    /// Cada entrada corre una vez, como en el fuzzer, con entradas de las que no se espera
    /// fallo: vacía, basura y un registro válido.
    #[test]
    fn los_puntos_de_entrada_no_fallan_con_entradas_comunes() {
        let dir =
            std::env::temp_dir().join(format!("quantic-fuzz-pendientes-{}", std::process::id()));
        pendientes(&dir, b"");
        pendientes(&dir, b"\x00\xff basura\n");
        let valida = Firmada {
            tx: quantic_l2_federada::Tx::Deposito {
                a: Hash48([7; 48]),
                origen: OutPoint {
                    txid: Hash48([8; 48]),
                    vout: 7,
                },
                monto: 1_007,
            },
            firma: None,
        };
        {
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let d = Disco::abrir(&dir).unwrap();
            d.guardar_pendientes(&[valida.clone(), valida]).unwrap();
        }
        let reg = std::fs::read(dir.join("pendientes.reg")).unwrap();
        pendientes(&dir, &reg);
        firmados(&dir, b"");
        firmados(&dir, b"\x05\x00\xff basura\n");
        let _ = std::fs::remove_dir_all(&dir);
        // Las semillas de `fuzz/semillas/l2_firmados` (sumas calculadas aparte, en Python) se
        // abren todas tal cual, y con las sumas recalculadas las que no terminan en una
        // escritura cortada (`semilla-cola_*`).
        let semillas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fuzz/semillas/l2_firmados");
        let mut n = 0;
        for e in std::fs::read_dir(&semillas).unwrap() {
            let p = e.unwrap().path();
            let b = std::fs::read(&p).unwrap();
            let (tal_cual, rehecho) = firmados_abre(&dir, &b);
            assert!(tal_cual, "{} no se abre", p.display());
            let cola = p
                .file_name()
                .is_some_and(|f| f.to_string_lossy().starts_with("semilla-cola_"));
            assert!(
                rehecho || cola || b.len() == 1,
                "{} no se abre con las sumas rehechas",
                p.display()
            );
            n += 1;
        }
        assert!(n >= 10, "{n} semillas");
        let _ = std::fs::remove_dir_all(&dir);
        for f in [mensajes, propuesta, espejo, pide_firma] {
            f(b"");
            f(b"\x00\xff basura\n");
        }
    }

    /// Cuántas entradas de un corpus de `l2_firmados` llegan a abrirse: tal cual y con las sumas
    /// recalculadas. `QUANTIC_CORPUS=<carpeta> cargo test -p quantic-l2-servicio --features
    /// fuzzing --lib -- --ignored --nocapture contar_corpus_firmados`.
    #[test]
    #[ignore = "a mano, con QUANTIC_CORPUS"]
    fn contar_corpus_firmados() {
        let Ok(c) = std::env::var("QUANTIC_CORPUS") else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("quantic-fuzz-contar-{}", std::process::id()));
        let (mut total, mut tal_cual, mut rehecho, mut alguno) = (0, 0, 0, 0);
        for e in std::fs::read_dir(c).unwrap() {
            let b = std::fs::read(e.unwrap().path()).unwrap();
            let (a, r) = firmados_abre(&dir, &b);
            total += 1;
            tal_cual += usize::from(a);
            rehecho += usize::from(r);
            alguno += usize::from(a || r);
        }
        let _ = std::fs::remove_dir_all(&dir);
        println!(
            "entradas {total}; se abren tal cual {tal_cual}; con sumas rehechas {rehecho}; alguna de las dos {alguno}"
        );
    }
}
