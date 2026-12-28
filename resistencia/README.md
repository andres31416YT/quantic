# Prueba de resistencia (regtest)

`resistencia.py` levanta 4 nodos `quanticd` regtest y el servicio de la L2, y los hace trabajar
durante horas con tráfico constante, cortes y reorganizaciones. Al final comprueba que todo
sigue cuadrando. Solo usa 127.0.0.1, carpetas temporales y datos de PRUEBA. Todo se apaga al
terminar, también con Ctrl-C. **No es una red pública** y no toca testnet ni mainnet.

## Qué hace

- **Tráfico.** Transferencias de la L2 por `POST /tx` (firmadas de antemano en tandas con
  `quantic-medicion l2-firmar`), lotes con `POST /armar`, transacciones de la L1 a nodos al azar
  y un bloque cada pocos segundos. El depósito de prueba de la L2 (1 QTIC, el de
  `l2-preparar`) alcanza para 9 090 transferencias, unas 2 h 45 min a una por segundo. Al
  agotarse, el script deja de mandar `/tx`, lo anota (`l2_saldo_agotado_en`) y sigue con lo
  demás.
- **Eventos** cada `--evento-min` a `--evento-max` minutos, al azar:
  - matar un nodo o el servicio (SIGKILL) y volver a arrancarlo;
  - reiniciar un nodo con SIGTERM;
  - partir la red en dos y forzar una reorganización de 1 a 20 bloques (`max_reorg_depth`), con
    cualquiera de las dos mitades como perdedora.

  Los nodos van en anillo a través de puentes TCP propios, así que cortar la red es cerrar dos
  puentes.
- **Comprobaciones** cada `--chequeo-min` minutos y al final:
  - misma punta en los 4 nodos y ninguno en modo seguro;
  - el conjunto UTXO, reconstruido bloque a bloque desde el nodo 0, está entero en los 4 nodos
    (`gettxout` de cada salida) y una muestra de 300 salidas gastadas no está;
  - emisión: ninguna coinbase cobra más que subsidio más tarifas; la suma de las coinbase es el
    subsidio teórico; y el valor del UTXO es la suma de las coinbase menos las tarifas, que se
    queman;
  - L2: ninguna transacción aceptada (respuesta 200) se perdió, y la raíz del servicio es la que
    se reconstruye desde los lotes publicados (`quantic-medicion l2-reconstruir`, que los
    vuelve a aplicar contra el nodo).
- **Recursos.** Cada minuto se anotan en `recursos.csv` la memoria (RSS), los descriptores
  abiertos y el disco de cada proceso.
- **Topes.** `--horas` de tráfico más `--margen-min` para cerrar, y `--disco-gb` para la carpeta
  de trabajo. Al pasar un tope cierra en orden y lo anota.

## Cómo se corre

Hace falta `quanticd` con RocksDB (`--features production`): el de por defecto guarda la cadena
en memoria y no ejercita el disco.

```sh
cargo build --release -p quantic-node --features production
cargo build --release -p quantic-medicion -p quantic-l2-servicio
python3.11 resistencia/resistencia.py \
    --quanticd target/release/quanticd \
    --medicion target/release/quantic-medicion \
    --servicio target/release/quantic-l2-servicio \
    --horas 3 --semilla 20261223 --salida /tmp/resistencia
python3.11 resistencia/informe.py /tmp/resistencia --md /tmp/resistencia/informe.md
```

La semilla queda en `plan.json`. Los eventos tienen su propio generador: con la misma semilla se
repite la misma secuencia (tipo, nodo, tiempo fuera, profundidad y lado de cada reorganización,
y los minutos entre eventos). El tráfico depende del reloj, así que la secuencia de
transacciones y bloques es parecida pero no idéntica, y un evento no cae siempre en el mismo
bloque.

**Puertos.** Cada proceso (nodos, coordinador, miembros, espejos y puentes) recibe un puerto
fuera del rango efímero del sistema (`/proc/sys/net/ipv4/ip_local_port_range`), sin repetir en
la corrida y libre al elegirlo: el sistema no se lo da a otro proceso por su cuenta. Si en el
primer arranque está ocupado igual, se elige otro y se cambia en las configuraciones que lo usan;
en los reinicios a mitad de corrida se conserva el mismo. Antes del tráfico se comprueba que cada
proceso sigue vivo, que es él quien escucha en sus puertos (no otro que los tomó) y que responde;
si falta uno, la corrida se detiene diciendo cuál. Pruebas, sin binarios de Quantic:

```sh
python3 -m unittest discover -s resistencia/pruebas
```

## Qué deja

- `bitacora.txt`: cada evento y cada comprobación, con la hora.
- `recursos.csv`: `t_s,rol,pid,rss_kib,fds,disco_bytes` por minuto.
- `resumen.json`: fallos, eventos, comprobaciones y contadores de tráfico.
- `plan.json`: los argumentos, con la semilla.

`informe.py` lo resume en Markdown. Para ver si algo crece sin parar, toma de cada proceso el
tramo más largo sin reinicio y calcula la pendiente y la mediana de cada cuarto. Dice que crece
si la mediana sube en los cuatro cuartos y el último supera al primero en más de un 10 %.

## L2 federada: coordinador, 15 miembros y 2 espejos

`federada.py` extiende la prueba con la L2 federada completa:
- un coordinador y 15 miembros, cada uno con una llave. Los pares miran a n0 y los impares a n1;
- 2 espejos, en n2 y n3, que copian los lotes del coordinador y de un miembro.

Además de los eventos de la cadena, hace caer al azar:
- `miembros`: de 1 a 4 miembros, entre 60 y 240 s. La L2 tiene que seguir (11 de 15).
- `cinco_caidos`: se caen 5. No se puede publicar ningún lote, nada aceptado se pierde, y al
  volver la L2 publica otro.
- `espejo`: un espejo, entre 5 y 30 s.
- `tasa`: llena las mempools de los 4 nodos con transacciones que pagan de 3 a 8 veces la tasa
  mínima (con un tope de 30), para que los lotes guardados o publicados queden por debajo.

Comprueba además:
- que ningún miembro firmó dos lotes distintos con el mismo número (lee `firmados.reg`);
- que los espejos coinciden con el coordinador;
- que el valor del puente cubre la deuda de la L2.

```sh
cargo build --release -p quantic-node --features production
cargo build --release -p quantic-medicion -p quantic-l2-servicio
python3.11 resistencia/federada.py \
    --quanticd target/release/quanticd --medicion target/release/quantic-medicion \
    --servicio target/release/quantic-l2-servicio --miembro target/release/quantic-l2-miembro \
    --espejo target/release/quantic-l2-espejo --horas 3 --semilla 20261224 --salida <carpeta>
```

El depósito de prueba alcanza, por defecto, para una transferencia por segundo durante
`--horas`, ×1,5. `--tipos miembros,tasa` limita los eventos, para corridas cortas.

## Resultados

En [`resultados/`](resultados/), una carpeta por corrida, con su informe.
