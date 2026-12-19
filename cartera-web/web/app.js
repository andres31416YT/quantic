// Interfaz de la cartera. No maneja llaves: se las pide todo al worker. Los textos se ponen
// siempre con textContent, nunca como HTML.
const $ = (id) => document.getElementById(id);
const PANTALLAS = ["inicio", "anotar", "comprobar", "restaurar", "proteger", "abrir", "cartera"];
const INACTIVIDAD = 10 * 60 * 1000;

let red, worker, espera = new Map(), siguiente = 0, abierta = false;

// --- worker ---
function pedir(op, ...args) {
  return new Promise((bien, mal) => {
    espera.set(++siguiente, { bien, mal });
    worker.postMessage({ id: siguiente, op, args });
  });
}

function nuevoWorker() {
  worker?.terminate();
  for (const { mal } of espera.values()) mal(new Error("Cartera bloqueada."));
  espera = new Map();
  worker = new Worker("worker.js", { type: "module" });
  worker.onmessage = ({ data: { id, valor, error } }) => {
    const p = espera.get(id);
    espera.delete(id);
    if (error === undefined) p?.bien(valor); else p?.mal(new Error(error));
  };
  worker.onerror = () => decir("No se pudo cargar la cartera en este navegador.", true);
  return pedir("iniciar", red);
}

// --- pantalla ---
function decir(texto, error = false) {
  $("mensaje").textContent = texto;
  $("mensaje").className = error ? "error" : "";
}

function ver(pantalla) {
  for (const p of PANTALLAS) $(p).hidden = p !== pantalla;
  // Nada secreto queda escrito al cambiar de pantalla.
  for (const c of document.querySelectorAll("input, textarea")) c.value = "";
  $("palabras").replaceChildren();
  $("pedidas").replaceChildren();
}

/** Corre `f` con los botones apagados y muestra su error. */
async function hacer(texto, f) {
  decir(texto);
  const botones = [...document.querySelectorAll("button:enabled")];
  for (const b of botones) b.disabled = true;
  try {
    await f();
  } catch (e) {
    decir(e.message, true);
  } finally {
    for (const b of botones) b.disabled = false;
  }
}

const alEnviar = (id, f) => $(id).addEventListener("submit", (e) => { e.preventDefault(); f(); });

// --- cartera guardada ---
const clave = () => `quantic-cartera-web-${red}`;

async function bloquear(texto = "") {
  abierta = false;
  for (const d of document.querySelectorAll("dialog")) d.close();
  for (const id of ["confirmado", "sin-confirmar", "inmaduro", "direccion"]) $(id).textContent = "—";
  $("movimientos").replaceChildren();
  ver(localStorage.getItem(clave()) ? "abrir" : "inicio");
  decir(texto);
  await nuevoWorker();
}

async function pintar() {
  const e = JSON.parse(await pedir("estado"));
  $("confirmado").textContent = e.confirmado;
  $("sin-confirmar").textContent = e.sin_confirmar;
  $("inmaduro").textContent = e.inmaduro;
  $("direccion").textContent = e.direccion;
  const [lado, celdas] = JSON.parse(await pedir("qr", e.direccion));
  const q = $("qr"), g = q.getContext("2d"), borde = 4;
  q.width = q.height = lado + 2 * borde;
  g.fillStyle = "#fff";
  g.fillRect(0, 0, q.width, q.height);
  g.fillStyle = "#000";
  for (let i = 0; i < celdas.length; i++)
    if (celdas[i] === "1") g.fillRect(borde + i % lado, borde + Math.floor(i / lado), 1, 1);
  $("movimientos").replaceChildren(...e.movimientos.map(([txid, altura, neto, conf]) => {
    const li = document.createElement("li");
    const donde = altura === null ? "sin confirmar" : `${conf} confirmaciones`;
    li.textContent = `${neto} QTIC · ${donde} · ${txid}`;
    return li;
  }));
  if (!e.movimientos.length) $("movimientos").textContent = "Todavía no hay movimientos.";
}

async function entrar() {
  abierta = true;
  ver("cartera");
  await pintar();
  decir("");
}

// --- crear y restaurar ---
$("ir-crear").onclick = () => hacer("", async () => {
  const frase = await pedir("crear");
  ver("anotar");
  $("palabras").replaceChildren(...frase.split(" ").map((p) => {
    const li = document.createElement("li");
    li.textContent = p;
    return li;
  }));
});
$("ir-comprobar").onclick = () => hacer("", async () => {
  const posiciones = await pedir("posiciones");
  ver("comprobar");
  for (const n of posiciones) {
    const l = document.createElement("label"), i = document.createElement("input");
    l.textContent = `Palabra n.º ${n}`;
    i.required = true;
    i.autocomplete = "off";
    i.autocapitalize = "none";
    i.spellcheck = false;
    l.append(i);
    $("pedidas").append(l);
  }
});
alEnviar("comprobar", () => hacer("", async () => {
  await pedir("comprobar", [...$("pedidas").querySelectorAll("input")].map((i) => i.value.trim()));
  ver("proteger");
}));
$("ir-restaurar").onclick = () => { decir(""); ver("restaurar"); };
alEnviar("restaurar", () => hacer("", async () => {
  await pedir("restaurar", $("frase").value, $("bip39").value);
  ver("proteger");
}));
alEnviar("proteger", () => hacer("Cifrando…", async () => {
  if ($("nueva").value !== $("repetida").value) throw new Error("Las contraseñas no coinciden.");
  // Otra pestaña pudo guardar una mientras tanto: nunca se pisa.
  if (localStorage.getItem(clave())) throw new Error("Ya hay una cartera en este navegador.");
  localStorage.setItem(clave(), await pedir("guardar", $("nueva").value));
  decir("Buscando movimientos…");
  await entrar();
}));
for (const b of document.querySelectorAll(".volver")) b.onclick = () => bloquear();

// --- abrir, bloquear y borrar ---
alEnviar("abrir", () => hacer("Abriendo…", async () => {
  const c = $("contrasena").value;
  $("contrasena").value = "";
  await pedir("abrir", localStorage.getItem(clave()) ?? "", c);
  decir("Buscando movimientos…");
  await entrar();
}));
$("actualizar").onclick = () => hacer("Actualizando…", async () => { await pintar(); decir(""); });
$("bloquear").onclick = () => bloquear("Cartera bloqueada.");
for (const b of document.querySelectorAll(".borrar"))
  b.onclick = () => { $("escriba").value = ""; $("seguro").showModal(); };
$("no-borrar").onclick = () => $("seguro").close();
alEnviar("borrar", () => {
  if ($("escriba").value.trim() !== "BORRAR") return;
  localStorage.removeItem(clave());
  bloquear("La cartera se borró de este navegador.");
});

let reloj;
function actividad() {
  clearTimeout(reloj);
  reloj = setTimeout(() => {
    if (abierta) bloquear("Cartera bloqueada por inactividad.");
  }, INACTIVIDAD);
}
for (const e of ["pointerdown", "keydown"]) addEventListener(e, actividad, { passive: true });
actividad();

// --- enviar ---
let revisado;
alEnviar("enviar", () => hacer("Preparando…", async () => {
  const r = JSON.parse(await pedir("preparar", $("destino").value.trim(), $("monto").value.trim()));
  for (const k of ["red", "destino", "monto", "tarifa", "tasa", "total"])
    $(`r-${k}`).textContent = r[k];
  revisado = r.txid;
  decir("");
  $("revisar").showModal();
}));
$("cancelar").onclick = () => $("revisar").close();
// Cerrar con Escape también cancela.
$("revisar").addEventListener("close", () => { revisado = undefined; });
$("confirmar").onclick = () => {
  const txid = revisado;
  $("revisar").close();
  if (!txid) return;
  hacer("Enviando…", async () => {
    try {
      await pedir("enviar", txid);
    } catch (e) {
      throw new Error(`${e.message}. Pulse Actualizar y mire los movimientos antes de reintentar.`);
    }
    $("destino").value = $("monto").value = "";
    await pintar();
    decir(`Enviado. Transacción: ${txid}`);
  });
};

// --- inicio ---
try {
  const r = await fetch("estado");
  if (!r.ok) throw new Error("El servidor no responde.");
  ({ red } = await r.json());
  $("red").textContent = `(${red})`;
  await bloquear();
} catch (e) {
  decir(e.message, true);
}
