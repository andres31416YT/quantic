// La prueba de trabajo del navegador da lo que comprueba el servidor: SHA-256 de node contra el
// de web/pow.js. Uso: node --test faucet/pruebas/
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

function pow(datos) {
  let r;
  const self = { postMessage: (n) => { r = n; } };
  vm.runInNewContext(readFileSync(new URL("../web/pow.js", import.meta.url), "utf8"),
    { self, TextEncoder });
  self.onmessage({ data: datos });
  return r;
}

test("el nonce es el primero que cumple, con cualquier largo de prefijo", () => {
  const bits = 10;
  for (let largo = 0; largo <= 130; largo++) {
    const reto = "a".repeat(largo), direccion = "rqt1q";
    const cumple = (n) => createHash("sha256").update(`${reto}:${direccion}:${n}`).digest()
      .readUInt32BE(0) >>> (32 - bits) === 0;
    let n = 0;
    while (!cumple(n)) n++;
    assert.equal(pow({ reto, bits, direccion }), n, `largo ${largo}`);
  }
});

test("los 20 bits por defecto se resuelven en un tiempo razonable", () => {
  const t = Date.now();
  const n = pow({ reto: "0".repeat(112), bits: 20, direccion: "tqt1" + "q".repeat(85) });
  assert.ok(Number.isSafeInteger(n));
  assert.ok(Date.now() - t < 60_000, `${Date.now() - t} ms`);
});
