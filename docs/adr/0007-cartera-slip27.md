# ADR 0007: derivación de la cartera con SLIP-0021 + SLIP-0027

- Estado: aceptado (2026-12-11, #66; propuesto el mismo día), antes del génesis
- Reemplaza a: la derivación KMAC256 propia sobre `m/44'/9733'/cuenta'/cambio'/índice'` (#64)

## Contexto

La cartera tiene que derivar, desde una sola frase BIP-39 de 24 palabras, llaves de tres
esquemas: ML-DSA-87 y Schnorr BIP-340 (hoja A, firma híbrida) y SLH-DSA-SHA2-256s (hoja B,
recuperación). Ninguno de los esquemas poscuánticos admite derivación pública, así que el árbol
es endurecido de punta a punta.

La primera versión (#64) usaba un árbol propio con KMAC256 y la forma de una ruta BIP-44. Al
pedir el tipo de moneda en SLIP-0044 (satoshilabs/slips#2125), SatoshiLabs sugirió evaluar
SLIP-0027, su propuesta de estándar para este mismo problema. Todavía no hay génesis, ni red, ni
fondos: cambiar la derivación no obliga a migrar a nadie.

## Decisión

Derivar con SLIP-0021 sin variantes y ubicar los insumos según SLIP-0027:

```text
m/"QTC-WALLET-v1"/moneda/cuenta/"qt-v1"/<esquema>/cambio/índice/<insumo>
```

- Esquemas del registro de SLIP-0027: `"ML-DSA-87"` (`"seed"`) y `"SLH-DSA-SHA2-256s"`
  (`"SK.seed"`, `"SK.prf"`, `"PK.seed"`).
- Schnorr no está en el registro (SLIP-0027, sección 10, deja la parte clásica de una
  construcción híbrida a la aplicación). Se usa la misma derivación con la etiqueta
  `"BIP-340"` y un nivel de reintento (`"sk"/intento`), como extensión propia de Quantic.
- La frase sigue siendo de 24 palabras y los esquemas no cambian.

Detalle, vectores y argumento de seguridad en `docs/cartera.md`.

## Alternativas

- **Mantener KMAC256 propio (#64).** Es correcto y no baja la seguridad, pero es un formato que
  solo implementa Quantic: ninguna cartera de hardware ni biblioteca lo conoce, y cada
  implementación nueva tendría que copiarlo.
- **SLIP-0010 con niveles endurecidos.** Selecciona el esquema en la raíz (un árbol por
  esquema), así que una cuenta no se puede entregar como un solo nodo, y arrastra el código de
  cadena de BIP-32, que sin derivación pública no sirve. SLIP-0027 lo descarta por esas razones
  (sección "Design rationale", punto 1).

## Consecuencias

- Una cartera de hardware o una biblioteca que implemente SLIP-0021/SLIP-0027 deriva las mismas
  llaves ML-DSA-87 y SLH-DSA desde la misma frase. La llave Schnorr necesita además la extensión
  `"BIP-340"`, que está documentada.
- Cambian todas las direcciones derivadas de una frase respecto de #64. No hay fondos afectados.
- Se reproducen los vectores oficiales de SLIP-0021 y SLIP-0027
  (`spec/vectors/externos/slip-0027.json`), además de los propios (`spec/vectors/cartera.json`).
- SLIP-0027 está en estado *Draft*. Si cambia antes del génesis, se revisa esta decisión; después
  del génesis, la derivación queda fija para las direcciones `"qt-v1"`, y un cambio futuro usa
  otra etiqueta de tipo de dirección por QIP.
- El número de moneda (1364478275, `"QTIC"` en ASCII; antes 9733, que pidió otra moneda en
  satoshilabs/slips#2142) sigue pendiente del registro en SLIP-0044.
