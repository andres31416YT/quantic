//! Lo que ve JavaScript (`web/worker.js`). La frase entra al crear o restaurar; después, nada de
//! aquí la devuelve.
use quantic_cli::{cartera::Nodo, nueva};
use quantic_wallet::Wallet;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;
use zeroize::Zeroizing;

use crate::{
    almacen::{self, Secreto},
    sesion::Sesion,
};

#[wasm_bindgen]
extern "C" {
    /// `POST /rpc` del servidor; la define el worker. Recibe y devuelve JSON.
    #[wasm_bindgen(js_name = consultarNodo, catch)]
    async fn consultar_nodo(cuerpo: String) -> Result<JsValue, JsValue>;
}

struct Servidor;

impl Nodo for Servidor {
    async fn call(&self, method: &str, params: Vec<Value>) -> anyhow::Result<Value> {
        let cuerpo = json!({ "method": method, "params": params }).to_string();
        let r = consultar_nodo(cuerpo).await.map_err(|e| {
            let m = js_texto(&e);
            anyhow::anyhow!(m.unwrap_or_else(|| "el servidor no responde".into()))
        })?;
        let mut v: Value = serde_json::from_str(&r.as_string().unwrap_or_default())?;
        match v["error"]["message"].as_str() {
            Some(m) => anyhow::bail!("el nodo respondió: {m}"),
            None => Ok(v["result"].take()),
        }
    }
}

fn js_texto(e: &JsValue) -> Option<String> {
    e.as_string()
}

fn error(e: anyhow::Error) -> JsError {
    JsError::new(&format!("{e:#}"))
}

/// Frase que todavía no se guardó.
struct Pendiente {
    secreto: Secreto,
    /// Posiciones que el usuario tiene que repetir; `None` si no hace falta o ya lo hizo.
    por_comprobar: Option<[usize; nueva::PALABRAS_A_COMPROBAR]>,
}

/// Estado de la cartera dentro del worker.
#[wasm_bindgen]
pub struct App {
    red: String,
    pendiente: Option<Pendiente>,
    sesion: Option<Sesion>,
}

#[wasm_bindgen]
impl App {
    /// Falla en mainnet.
    #[wasm_bindgen(constructor)]
    pub fn new(red: &str) -> Result<App, JsError> {
        crate::red(red).map_err(error)?;
        Ok(App {
            red: red.into(),
            pendiente: None,
            sesion: None,
        })
    }

    /// Frase nueva, para que el usuario la anote.
    pub fn crear(&mut self) -> Result<String, JsError> {
        let (_, frase) = Wallet::generate()?;
        let n = frase.split_whitespace().count();
        let texto = frase.to_string();
        self.pendiente = Some(Pendiente {
            secreto: Secreto {
                frase,
                bip39: Zeroizing::default(),
            },
            por_comprobar: Some(nueva::posiciones_al_azar(n).map_err(error)?),
        });
        Ok(texto)
    }

    /// Qué palabras hay que repetir (desde 1).
    pub fn posiciones(&self) -> Vec<u32> {
        let p = self.pendiente.as_ref().and_then(|p| p.por_comprobar);
        p.map_or(Vec::new(), |p| p.iter().map(|i| *i as u32 + 1).collect())
    }

    /// Comprueba las palabras anotadas.
    pub fn comprobar(&mut self, palabras: Vec<String>) -> Result<(), JsError> {
        let p = self
            .pendiente
            .as_mut()
            .ok_or_else(|| JsError::new("no hay una frase nueva"))?;
        let Some(posiciones) = p.por_comprobar else {
            return Ok(());
        };
        if palabras.len() != posiciones.len() {
            return Err(JsError::new("faltan palabras"));
        }
        let r: Vec<_> = posiciones
            .iter()
            .copied()
            .zip(palabras.iter().map(String::as_str))
            .collect();
        nueva::comprobar(&p.secreto.frase, &r).map_err(|n| {
            JsError::new(&format!("la palabra n.º {n} no coincide: revise su papel"))
        })?;
        p.por_comprobar = None;
        Ok(())
    }

    /// Toma una frase existente. No la guarda.
    pub fn restaurar(&mut self, frase: String, bip39: String) -> Result<(), JsError> {
        let (frase, bip39) = (Zeroizing::new(frase), Zeroizing::new(bip39));
        let palabras: Vec<_> = frase.split_whitespace().collect();
        let frase = Zeroizing::new(palabras.join(" ").to_lowercase());
        Wallet::from_mnemonic(&frase, &bip39)?;
        self.pendiente = Some(Pendiente {
            secreto: Secreto { frase, bip39 },
            por_comprobar: None,
        });
        Ok(())
    }

    /// Cifra la frase pendiente, abre la cartera y devuelve lo que se guarda en el navegador.
    pub fn guardar(&mut self, contrasena: String) -> Result<String, JsError> {
        let contrasena = Zeroizing::new(contrasena);
        let p = self
            .pendiente
            .take_if(|p| p.por_comprobar.is_none())
            .ok_or_else(|| JsError::new("compruebe primero la frase"))?;
        let r = almacen::cifrar(&p.secreto, &self.red, &contrasena)
            .and_then(|t| Ok((t, Sesion::abrir(&self.red, &p.secreto)?)));
        match r {
            Ok((t, s)) => {
                self.sesion = Some(s);
                Ok(t)
            }
            Err(e) => {
                // Una contraseña corta no obliga a empezar de nuevo.
                self.pendiente = Some(p);
                Err(error(e))
            }
        }
    }

    /// Abre la cartera guardada.
    pub fn abrir(&mut self, guardada: &str, contrasena: String) -> Result<(), JsError> {
        let contrasena = Zeroizing::new(contrasena);
        let s = almacen::descifrar(guardada, &self.red, &contrasena)
            .and_then(|s| Sesion::abrir(&self.red, &s))
            .map_err(error)?;
        self.sesion = Some(s);
        Ok(())
    }

    fn sesion(&mut self) -> Result<&mut Sesion, JsError> {
        self.sesion
            .as_mut()
            .ok_or_else(|| JsError::new("la cartera está bloqueada"))
    }

    /// Primeras `n` direcciones de recepción (las mismas que `quantic-cli address --listar`).
    pub fn direcciones(&mut self, n: usize) -> Result<Vec<String>, JsError> {
        let c = self.sesion()?.cartera();
        c.direcciones()
            .iter()
            .filter(|d| !d.change)
            .take(n)
            .map(|d| c.texto(d).map_err(error))
            .collect()
    }

    /// [`crate::sesion::Estado`] en JSON.
    pub async fn estado(&mut self) -> Result<String, JsError> {
        let e = self.sesion()?.estado(&Servidor).await.map_err(error)?;
        Ok(serde_json::to_string(&e)?)
    }

    /// [`crate::sesion::Resumen`] en JSON.
    pub async fn preparar(&mut self, destino: &str, monto: &str) -> Result<String, JsError> {
        let s = self.sesion()?;
        let r = s.preparar(&Servidor, destino, monto).await.map_err(error)?;
        Ok(serde_json::to_string(&r)?)
    }

    /// Envía lo preparado. Devuelve el txid.
    pub async fn enviar(&mut self, txid: &str) -> Result<String, JsError> {
        self.sesion()?.enviar(&Servidor, txid).await.map_err(error)
    }

    /// QR: `[lado, módulos]` en JSON.
    pub fn qr(&self, texto: &str) -> Result<String, JsError> {
        Ok(serde_json::to_string(&crate::qr(texto).map_err(error)?)?)
    }
}
