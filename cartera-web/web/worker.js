// La cartera (WebAssembly) vive en este worker: la página no tiene acceso a las llaves. Para
// bloquearla, la página termina el worker y con él su memoria.
import init, { App } from "./nucleo.js";

// Única salida a la red, siempre al mismo servidor: consultas por compromiso y tx ya firmadas.
self.consultarNodo = async (cuerpo) => {
  let r, texto;
  try {
    r = await fetch("rpc", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: cuerpo,
    });
    texto = await r.text();
  } catch {
    throw "el servidor no responde: revise su conexión";
  }
  if (r.ok) return texto;
  let m;
  try { m = JSON.parse(texto).error; } catch { /* no era JSON */ }
  throw typeof m === "string" ? m : `el servidor respondió ${r.status}`;
};

const PERMITIDAS = new Set(["crear", "posiciones", "comprobar", "restaurar", "guardar", "abrir",
  "estado", "preparar", "enviar", "qr"]);
let app;

async function atender({ id, op, args }) {
  try {
    if (op === "iniciar") {
      await init();
      app = new App(args[0]);
      self.postMessage({ id, valor: null });
    } else if (PERMITIDAS.has(op)) {
      self.postMessage({ id, valor: await app[op](...args) });
    } else throw new Error("operación desconocida");
  } catch (e) {
    self.postMessage({ id, error: e instanceof Error ? e.message : String(e) });
  }
}

// De a una: la cartera no admite dos operaciones a la vez.
let cola = Promise.resolve();
self.onmessage = (e) => { cola = cola.then(() => atender(e.data)); };
