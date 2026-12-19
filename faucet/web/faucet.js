"use strict";
const $ = (id) => document.getElementById(id);

async function pedir(ruta, opciones) {
  const r = await fetch(ruta, opciones);
  let j = {};
  try { j = await r.json(); } catch { /* sin cuerpo JSON */ }
  if (!r.ok) throw new Error(j.error || "El faucet no respondió bien. Pruebe más tarde.");
  return j;
}

// La prueba de trabajo corre en un worker para no congelar la página.
function resolver(reto, bits, direccion) {
  return new Promise((bien, mal) => {
    const w = new Worker("pow.js");
    w.onmessage = (e) => { w.terminate(); bien(e.data); };
    w.onerror = () => { w.terminate(); mal(new Error("El navegador no pudo hacer la comprobación.")); };
    w.postMessage({ reto, bits, direccion });
  });
}

let estado;
pedir("estado").then((e) => {
  estado = e;
  $("red").textContent = `(${e.red})`;
  $("prefijo").textContent = `(${e.prefijo}…)`;
  $("resumen").textContent =
    `Entrega ${e.monto} QTIC de ${e.red}, una vez cada ${e.horas} h por dirección y por conexión.`;
  $("pedir").disabled = false;
}).catch((e) => { $("resumen").textContent = e.message; });

$("pedido").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const direccion = $("direccion").value.trim();
  const decir = (t) => { $("resultado").textContent = t; };
  $("pedir").disabled = true;
  try {
    const cuerpo = { direccion };
    if (estado.captcha) {
      decir("Comprobando el navegador… puede tardar unos segundos.");
      const { reto, bits } = await pedir("reto");
      cuerpo.reto = reto;
      cuerpo.nonce = await resolver(reto, bits, direccion);
    }
    decir("Enviando…");
    const { txid } = await pedir("enviar", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(cuerpo),
    });
    decir(`Enviado. Transacción: ${txid}`);
  } catch (e) {
    decir(e.message);
  } finally {
    $("pedir").disabled = false;
  }
});
