"use strict";
// Busca el nonce de la prueba de trabajo (faucet/src/reto.rs). SHA-256 propio porque
// crypto.subtle es asíncrono (lentísimo para millones de hashes). No protege ningún secreto.
const K = new Uint32Array(64);
const H0 = new Uint32Array(8);
{
  // Constantes de FIPS 180-4: partes fraccionarias de raíces cúbicas y cuadradas de los primos.
  const frac = (x) => Math.floor((x - Math.floor(x)) * 2 ** 32);
  for (let n = 2, i = 0; i < 64; n++) {
    let primo = true;
    for (let d = 2; d * d <= n; d++) if (n % d === 0) primo = false;
    if (!primo) continue;
    if (i < 8) H0[i] = frac(Math.sqrt(n));
    K[i++] = frac(Math.cbrt(n));
  }
}

const W = new Uint32Array(64);
function comprimir(h, b, desde) {
  for (let i = 0; i < 16; i++, desde += 4)
    W[i] = (b[desde] << 24) | (b[desde + 1] << 16) | (b[desde + 2] << 8) | b[desde + 3];
  for (let i = 16; i < 64; i++) {
    const x = W[i - 15], y = W[i - 2];
    W[i] = W[i - 16] + W[i - 7]
      + (((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3))
      + (((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10));
  }
  let [a, b1, c, d, e, f, g, z] = h;
  for (let i = 0; i < 64; i++) {
    const t = (z + (((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7)))
      + ((e & f) ^ (~e & g)) + K[i] + W[i]) | 0;
    const u = ((((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10)))
      + ((a & b1) ^ (a & c) ^ (b1 & c))) | 0;
    z = g; g = f; f = e; e = (d + t) | 0; d = c; c = b1; b1 = a; a = (t + u) | 0;
  }
  h[0] += a; h[1] += b1; h[2] += c; h[3] += d; h[4] += e; h[5] += f; h[6] += g; h[7] += z;
}

function resolver(reto, bits, direccion) {
  const prefijo = new TextEncoder().encode(`${reto}:${direccion}:`);
  // Los bloques completos del prefijo no cambian: se comprimen una sola vez.
  const fijos = prefijo.length - (prefijo.length % 64);
  const base = H0.slice();
  for (let i = 0; i < fijos; i += 64) comprimir(base, prefijo, i);
  const resto = prefijo.subarray(fijos);
  const h = new Uint32Array(8);
  for (let nonce = 0; ; nonce++) {
    const n = String(nonce);
    const largo = resto.length + n.length;
    const b = new Uint8Array(largo + 9 > 64 ? 128 : 64);
    b.set(resto);
    for (let i = 0; i < n.length; i++) b[resto.length + i] = n.charCodeAt(i);
    b[largo] = 0x80;
    new DataView(b.buffer).setUint32(b.length - 4, (fijos + largo) * 8);
    h.set(base);
    for (let i = 0; i < b.length; i += 64) comprimir(h, b, i);
    if (Math.clz32(h[0]) >= bits) return nonce;
  }
}

self.onmessage = (e) => self.postMessage(resolver(e.data.reto, e.data.bits, e.data.direccion));
