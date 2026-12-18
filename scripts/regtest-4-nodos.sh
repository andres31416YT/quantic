#!/usr/bin/env bash
# Red regtest de 4 nodos en anillo, en Docker. Comprueba:
#   1. que los 4 se conectan y sincronizan;
#   2. que el tráfico P2P va cifrado (captura con tcpdump: ningún id de bloque en claro);
#   3. partición y reunión: gana la rama con más trabajo (reorg de 5 ≤ 20);
#   4. partición con divergencia de 25 > 20: la mitad que tendría que deshacer entra en modo seguro;
#   5. minería fusionada: getauxblock, un pool simulado mina la AuxPoW y submitauxblock la entrega;
#   6. cartera de quantic-cli y mempool.dat: madurar, enviar (con confirmación), reiniciar con la tx
#      en la mempool (se recarga revalidada), confirmar y reiniciar otra vez (saldo en RocksDB).
# Uso: scripts/regtest-4-nodos.sh   (OUT=dir para guardar captura y registros)
set -euo pipefail
cd "$(dirname "$0")/.."

C="docker compose -f docker/docker-compose.regtest.yml -p quantic-regtest"
OUT=${OUT:-$(mktemp -d)}
mkdir -p "$OUT"
CAP=quantic-regtest-cap
MNEMONIC="abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art"

ok() { echo "  ✓ $*"; }
die() {
  echo "  ✗ $*" >&2
  for n in n1 n2 n3 n4; do
    echo "--- $n: getchaintips / getsafemode / getpeerinfo ---" >&2
    rpc "$n" getchaintips >&2 || true
    rpc "$n" getsafemode >&2 || true
    rpc "$n" getpeerinfo >&2 || true
  done
  exit 1
}
cleanup() {
  local code=$?
  $C logs --no-color >"$OUT/nodos.log" 2>&1 || true
  docker rm -f "$CAP" >/dev/null 2>&1 || true
  $C down -v >/dev/null 2>&1 || true
  if [ "$code" -ne 0 ]; then
    echo "--- últimas líneas de los nodos ---"
    tail -n 80 "$OUT/nodos.log" || true
  fi
  echo "Registros y captura en $OUT"
}
trap cleanup EXIT

# rpc <nodo> <método> [parámetros JSON...] → imprime "result" (JSON o texto).
rpc() {
  local n=$1
  shift
  $C exec -T "$n" sh -c \
    'quantic-cli --network regtest --datadir /home/quantic/.quantic rpc "$@"' _ "$@" |
    python3 -c 'import json,sys; r=json.load(sys.stdin)
if "error" in r: sys.exit("RPC: " + json.dumps(r["error"]))
v=r["result"]; print(v if isinstance(v,str) else json.dumps(v))'
}
height() { rpc "$1" getblockchaininfo | python3 -c 'import json,sys; print(json.load(sys.stdin)["blocks"])'; }
best() { rpc "$1" getbestblockhash; }
ip() { docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$($C ps -q "$1")"; }
# Cada mitad mina a su propia dirección: con la misma dirección, el mismo padre y la misma
# hora (la mediana + 1 manda cuando se mina rápido) las dos "ramas" serían bloques idénticos.
mine() {
  local to=$ADDR
  case $1 in n3 | n4) to=$ADDR2 ;; esac
  rpc "$1" generatetoaddress "$2" "\"$to\"" >/dev/null
}

# wait_until <segundos> <descripción> <comando...>
wait_until() {
  local secs=$1 what=$2
  shift 2
  for _ in $(seq 1 "$secs"); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 1
  done
  die "tiempo agotado: $what"
}
same_tip() {
  local t
  t=$(best "$1")
  for n in "${@:2}"; do [ "$(best "$n")" = "$t" ] || return 1; done
}
at_height() { [ "$(height "$1")" = "$2" ]; }
# linked <a> <b>: a tiene una conexión saliente con b (la de su `addnode`). Contar conexiones no
# basta: un nodo cuyo `addnode` falló al arrancar puede tener 2 con el mismo vecino (entrante y
# saliente) y el anillo quedar cortado hasta el reintento (cada 60 s).
linked() {
  local want
  want=$(ip "$2")
  rpc "$1" getpeerinfo | python3 -c 'import json,sys
want=sys.argv[1]
sys.exit(0 if any(not p["inbound"] and p["addr"].rsplit(":",1)[0]==want for p in json.load(sys.stdin)) else 1)' "$want"
}

partition() {
  local i1 i2 i3 i4
  i1=$(ip n1) i2=$(ip n2) i3=$(ip n3) i4=$(ip n4)
  for n in n1 n2; do for x in "$i3" "$i4"; do rpc "$n" setban "\"$x\"" '"add"' >/dev/null; done; done
  for n in n3 n4; do for x in "$i1" "$i2"; do rpc "$n" setban "\"$x\"" '"add"' >/dev/null; done; done
}
heal() {
  for n in n1 n2 n3 n4; do rpc "$n" clearbanned >/dev/null; done
  rpc n2 addnode "\"$(ip n3):29733\"" '"onetry"' >/dev/null
  rpc n4 addnode "\"$(ip n1):29733\"" '"onetry"' >/dev/null
}

# guardar_frase <nodo> <nombre> <frase>: deja la frase en /tmp/.<nombre> del contenedor (tmpfs en
# memoria: no queda en el volumen del nodo y se va con el contenedor), con permisos 0600. Pasa por la entrada estándar: nunca por los argumentos ni por el entorno de
# un proceso (`docker exec -e` la pondría en los argumentos de `docker`, visibles con `ps`).
guardar_frase() {
  printf '%s\n' "$3" | $C exec -T "$1" sh -c 'umask 077 && cat > "/tmp/.$0"' "$2"
  [ "$($C exec -T "$1" stat -c %a "/tmp/.$2")" = 600 ] || die "la frase de $1 no quedó en 0600"
}
# Archivo de la frase dentro del contenedor.
frase_en() { echo "/tmp/.$1"; }

echo "== Construyendo y levantando 4 nodos"
$C build
$C up -d
for n in n1 n2 n3 n4; do wait_until 60 "RPC de $n" rpc "$n" getconnectioncount; done
for n in n1 n3; do guardar_frase "$n" frase-prueba "$MNEMONIC"; done
ADDR=$($C exec -T n1 quantic-cli --network regtest address --frase-archivo "$(frase_en frase-prueba)" | tail -n 1)
ADDR2=$($C exec -T n1 quantic-cli --network regtest address --hrp rqt --index 1 --frase-archivo "$(frase_en frase-prueba)" | tail -n 1)
[ "$ADDR" != "$ADDR2" ] || die "las dos direcciones de minado son iguales"
for pair in "n1 n2" "n2 n3" "n3 n4" "n4 n1"; do
  # shellcheck disable=SC2086
  wait_until 90 "anillo: ${pair% *} → ${pair#* }" linked $pair
done
ok "anillo conectado"

echo "== Sincronización y cifrado"
docker run -d --name "$CAP" --net "container:$($C ps -q n1)" -v "$OUT:/cap" \
  nicolaka/netshoot:v0.13 tcpdump -i any -U -w /cap/n1.pcap tcp port 29733 >/dev/null
sleep 2
mine n1 10
wait_until 60 "los 4 en la altura 10" same_tip n1 n2 n3 n4
at_height n4 10 || die "n4 no está en 10"
ok "10 bloques minados en n1 llegaron a los 4"
sleep 2
docker stop "$CAP" >/dev/null
for h in $(seq 1 10); do rpc n1 getblockhash "$h"; done >"$OUT/ids.txt"
python3 - "$OUT/n1.pcap" "$OUT/ids.txt" <<'PY'
import sys
pcap = open(sys.argv[1], "rb").read()
ids = [bytes.fromhex(l.strip()) for l in open(sys.argv[2]) if l.strip()]
if len(pcap) < 2000:
    sys.exit(f"captura casi vacía ({len(pcap)} B): no se vio el tráfico")
leaks = [i.hex()[:16] for i in ids if i in pcap]
if leaks:
    sys.exit(f"ids de bloque EN CLARO en la captura: {leaks}")
print(f"  ✓ {len(pcap)} B capturados, 0 de {len(ids)} ids de bloque en claro")
PY

echo "== Partición y reunión (reorg de 5)"
partition
mine n1 5
mine n3 8
wait_until 30 "n2 sigue a n1" same_tip n1 n2
wait_until 30 "n4 sigue a n3" same_tip n3 n4
[ "$(best n1)" != "$(best n3)" ] || die "las mitades no divergieron"
at_height n1 15 || die "n1 en $(height n1), no en 15"
at_height n3 18 || die "n3 en $(height n3), no en 18"
ok "mitades divergentes: 15 contra 18"
heal
wait_until 90 "convergencia en la rama de 18" same_tip n3 n1 n2 n4
at_height n1 18 || die "n1 no está en 18"
rpc n1 getchaintips | python3 -c 'import json,sys
t=json.load(sys.stdin)
if not any(x["status"]=="valid-fork" and x["branchlen"]==5 for x in t): sys.exit(f"getchaintips sin la rama vieja: {t}")'
[ "$(rpc n1 getsafemode)" = "false" ] || die "modo seguro inesperado"
ok "n1 y n2 reorganizaron 5 bloques hacia la rama con más trabajo"

echo "== Partición profunda (25 > 20): modo seguro"
partition
mine n1 25
mine n3 30
wait_until 60 "n2 sigue a n1" same_tip n1 n2
wait_until 60 "n4 sigue a n3" same_tip n3 n4
before=$(best n1)
heal
for _ in $(seq 1 90); do
  [ "$(rpc n1 getsafemode)" != "false" ] && [ "$(rpc n2 getsafemode)" != "false" ] && break
  sleep 1
done
[ "$(rpc n1 getsafemode)" != "false" ] || die "n1 no entró en modo seguro"
[ "$(rpc n2 getsafemode)" != "false" ] || die "n2 no entró en modo seguro"
[ "$(best n1)" = "$before" ] || die "n1 deshizo más de 20 bloques"
[ "$(rpc n3 getsafemode)" = "false" ] || die "n3 no debía entrar en modo seguro"
at_height n3 48 || die "n3 no está en 48"
ok "n1 y n2 en modo seguro sin deshacer 25 bloques; n3 y n4 siguen en su rama (48)"

echo "== Minería fusionada por RPC (getauxblock / submitauxblock)"
# Un "pool" en Python hace lo que haría con Bitcoin: pone el compromiso una vez en su coinbase,
# arma la rama Merkle y mina el encabezado de 80 B hasta el objetivo de Quantic.
work=$(rpc n3 getauxblock "\"$ADDR2\"")
aux=$(python3 - "$work" <<'PY'
import hashlib, json, struct, sys
w = json.loads(sys.argv[1])
d = lambda b: hashlib.sha256(hashlib.sha256(b).digest()).digest()
script = bytes([3, 0x40, 0x0d, 0x03]) + bytes.fromhex(w["commitment"])
cb = (struct.pack("<I", 1) + b"\x01" + bytes(32) + struct.pack("<I", 0xffffffff)
      + bytes([len(script)]) + script + struct.pack("<I", 0xffffffff)
      + b"\x01" + struct.pack("<Q", 625000000) + b"\x00" + struct.pack("<I", 0))
sib = bytes([0x42]) * 32
root = d(d(cb) + sib)
target = int(w["target"], 16)
for nonce in range(1 << 32):
    hdr = (struct.pack("<I", 0x20000000) + bytes([0x11]) * 32 + root
           + struct.pack("<III", 1700000000, 0x17030ecd, nonce))
    if int.from_bytes(d(hdr), "little") <= target:
        break
# AuxPow: coinbase (CompactSize + bytes), rama (CompactSize + 32 B c/u), encabezado (80 B).
assert len(cb) < 253
print((bytes([len(cb)]) + cb + b"\x01" + sib + hdr).hex())
PY
)
hash=$(python3 -c 'import json,sys; print(json.loads(sys.argv[1])["hash"])' "$work")
[ "$(rpc n3 submitauxblock "\"$hash\"" "\"$aux\"")" = "true" ] || die "submitauxblock rechazado"
wait_until 60 "el bloque fusionado llega a n4" same_tip n3 n4
at_height n4 49 || die "n4 no está en 49"
[ "$(best n4)" = "$hash" ] || die "la punta de n4 no es el bloque fusionado"
ok "bloque minado por fusión en n3 (49) aceptado y propagado a n4"
echo "== Cartera y mempool persistente (reinicios con RocksDB)"
# cli <nodo> <nombre de la frase> <comando> [args...]: quantic-cli de cartera con la frase de
# `guardar_frase` (archivo 0600; nunca en los argumentos ni en el entorno).
cli() {
  local n=$1 frase=$2 cmd=$3
  shift 3
  $C exec -T "$n" quantic-cli --network regtest --datadir /home/quantic/.quantic \
    "$cmd" --frase-archivo "$(frase_en "$frase")" "$@"
}
in_mempool() {
  rpc "$1" getrawmempool | python3 -c 'import json,sys; sys.exit(0 if sys.argv[1] in json.load(sys.stdin) else 1)' "$2"
}
json_field() { python3 -c 'import json,sys; print(json.loads(sys.argv[1])[sys.argv[2]])' "$1" "$2"; }
rpc_up() { rpc "$1" getblockchaininfo; }
# Con la salida redirigida, new-wallet se niega a mostrar la frase; con --archivo la deja en
# un archivo nuevo 0600 del tmpfs. El script la copia para volver a escribirla tras reiniciar.
if $C exec -T n4 quantic-cli new-wallet >"$OUT/new-wallet.txt" 2>&1; then
  die "new-wallet mostró la frase con la salida redirigida"
fi
grep -q "salida redirigida" "$OUT/new-wallet.txt" || die "new-wallet: $(cat "$OUT/new-wallet.txt")"
$C exec -T n4 quantic-cli new-wallet --archivo "$(frase_en frase-nueva)" 2>/dev/null
[ "$($C exec -T n4 stat -c %a "$(frase_en frase-nueva)")" = 600 ] || die "new-wallet --archivo sin 0600"
W2=$($C exec -T n4 cat "$(frase_en frase-nueva)")
[ "$(echo "$W2" | wc -w)" = 24 ] || die "new-wallet no dio 24 palabras"
DEST=$(cli n4 frase-nueva address 2>/dev/null | tail -n 1)
DEST_TQT=$($C exec -T n4 quantic-cli --network testnet address --frase-archivo "$(frase_en frase-nueva)" 2>/dev/null | tail -n 1)
mine n3 101
wait_until 90 "n4 sigue a n3 (altura 150)" same_tip n3 n4
saldo=$(cli n3 frase-prueba saldo --json)
[ "$(json_field "$saldo" confirmado)" -gt 150000000 ] || die "sin saldo gastable: $saldo"
if cli n3 frase-prueba enviar "$DEST_TQT" 1 </dev/null >"$OUT/otra-red.txt" 2>&1; then
  die "aceptó una dirección de testnet en regtest"
fi
grep -q "es de testnet" "$OUT/otra-red.txt" || die "mensaje sin la red: $(cat "$OUT/otra-red.txt")"
if echo no | cli n3 frase-prueba enviar "$DEST" 1.5 >"$OUT/cancelado.txt" 2>&1; then
  die "envió sin la confirmación"
fi
[ "$(json_field "$(rpc n3 getmempoolinfo)" size)" = 0 ] || die "quedó algo en la mempool sin confirmar"
ok "dirección de otra red rechazada; sin «si» no se envía nada"
TXID=$(echo si | cli n3 frase-prueba enviar "$DEST" 1.5 2>"$OUT/enviar.txt" | tail -n 1)
[[ "$TXID" =~ ^[0-9a-f]{96}$ ]] || die "enviar no devolvió un txid: $TXID $(cat "$OUT/enviar.txt")"
wait_until 30 "la tx llega a la mempool de n4" in_mempool n4 "$TXID"
ok "enviados 1.5 QTIC de n3 a una cartera nueva de n4 ($TXID)"
# Cartera vigilada de n4 (sin llaves): DEST importada; con minconf 0 ve el depósito en la mempool.
rpc n4 importaddresses "[\"$DEST\"]" '"deposito"' >/dev/null
[ "$(rpc n4 getbalance 0)" = 150000000 ] || die "getbalance 0 de la cartera vigilada: $(rpc n4 getbalance 0)"
$C restart n4 >/dev/null
wait_until 60 "RPC de n4 después de reiniciar" rpc_up n4
# /tmp es tmpfs: el reinicio borró la frase. Se comprueba y se vuelve a escribir.
! $C exec -T n4 test -e "$(frase_en frase-nueva)" || die "la frase sobrevivió al reinicio de n4"
guardar_frase n4 frase-nueva "$W2"
# Los registros traen colores ANSI entre el campo y su valor: se quitan antes de buscar.
logs_n4() { $C logs --no-color n4 | sed 's/\x1b\[[0-9;]*m//g'; }
logs_n4 | grep "mempool.dat recargada" | tail -n 1 | grep -q "aceptadas=1" ||
  die "n4 no recargó la tx de mempool.dat: $(logs_n4 | grep mempool.dat | tail -n 3)"
in_mempool n4 "$TXID" || die "la tx no está en la mempool de n4 después de reiniciar"
ok "n4 reinició con la tx en mempool.dat: recargada y revalidada contra su UTXO en disco"
rpc n4 addnode "\"$(ip n3):29733\"" '"onetry"' >/dev/null
mine n3 1
wait_until 60 "n4 recibe el bloque 151" same_tip n3 n4
saldo=$(cli n4 frase-nueva saldo --json)
[ "$(json_field "$saldo" confirmado)" = 150000000 ] || die "saldo de la cartera nueva: $saldo"
[ "$(json_field "$saldo" sin_confirmar)" = 0 ] || die "quedó saldo sin confirmar: $saldo"
# address consulta al nodo: la 0 (DEST) ya recibió fondos, la 1 no.
cli n4 frase-nueva address --listar 2 2>/dev/null >"$OUT/listar.txt"
grep -qE "^ +0  $DEST  YA RECIBIÓ FONDOS" "$OUT/listar.txt" || die "address --listar: $(cat "$OUT/listar.txt")"
grep -qE "^ +1  rqt1[0-9a-z]+  sin usar$" "$OUT/listar.txt" || die "address --listar: $(cat "$OUT/listar.txt")"
$C restart n4 >/dev/null
wait_until 60 "RPC de n4 después del segundo reinicio" rpc_up n4
guardar_frase n4 frase-nueva "$W2"
saldo=$(cli n4 frase-nueva saldo --json)
[ "$(json_field "$saldo" confirmado)" = 150000000 ] || die "saldo después de reiniciar: $saldo"
# n4 tiene txindex y addrindex (RocksDB): después de dos reinicios siguen al día.
rpc n4 getindexinfo | grep -q '"addrindex"' || die "n4 sin addrindex: $(rpc n4 getindexinfo)"
bal=$(rpc n4 getaddressbalance "[\"$DEST\"]")
[ "$(json_field "$bal" balance)" = 150000000 ] || die "getaddressbalance de n4: $bal"
rpc n4 getrawtransaction "\"$TXID\"" true | grep -q '"blockhash"' ||
  die "getrawtransaction sin id de bloque falló en n4 (txindex)"
# La cartera vigilada (columna wallet en RocksDB) sobrevivió a dos reinicios y siguió los bloques.
w=$(rpc n4 getwalletinfo)
[ "$(json_field "$w" addresses)" = 1 ] || die "getwalletinfo después de reiniciar: $w"
[ "$(rpc n4 getbalance)" = 150000000 ] || die "getbalance después de reiniciar: $(rpc n4 getbalance)"
rpc n4 listsinceblock | grep -q "\"txid\": \"$TXID\"" ||
  die "listsinceblock sin el depósito: $(rpc n4 listsinceblock)"
ok "cartera vigilada de n4: importada, persistente en RocksDB y al día después de dos reinicios"
# n3 no tiene índices: el error lo dice.
if rpc n3 getrawtransaction "\"$TXID\"" >/dev/null 2>&1; then die "n3 encontró la tx sin txindex"; fi
cli n4 frase-nueva historial --json >"$OUT/historial.json"
python3 - "$OUT/historial.json" "$TXID" <<'PY'
import json, sys
h = json.load(open(sys.argv[1]))
ok = len(h) == 1 and h[0]["txid"] == sys.argv[2] and h[0]["received"] == 150000000
if not (ok and h[0]["height"] == 151):
    sys.exit(f"historial inesperado: {h}")
PY
cli n3 frase-prueba historial >"$OUT/historial-n3.txt"
cli n3 frase-prueba listar-utxo >"$OUT/utxo-n3.txt"
grep -q "$TXID" "$OUT/historial-n3.txt" || die "el envío no figura en el historial de n3"
# listar-utxo: el cambio del envío (salida 1, ya confirmado y sin notas) y la línea de total.
grep -qE "^$TXID:1  [0-9]+\.[0-9]{8} QTIC  [0-9]+ conf\.$" "$OUT/utxo-n3.txt" ||
  die "listar-utxo no muestra el cambio $TXID:1: $(grep "$TXID" "$OUT/utxo-n3.txt")"
tail -n 1 "$OUT/utxo-n3.txt" | grep -qE "^total: [0-9]+\.[0-9]{8} QTIC en [0-9]+ monedas; gastable ahora: [0-9]+\.[0-9]{8} QTIC$" ||
  die "listar-utxo sin la línea de total: $(tail -n 1 "$OUT/utxo-n3.txt")"
# Ninguna salida de la cartera ni ningún registro muestra una frase.
for f in "$OUT/otra-red.txt" "$OUT/cancelado.txt" "$OUT/enviar.txt" "$OUT/historial.json" \
  "$OUT/historial-n3.txt" "$OUT/utxo-n3.txt" "$OUT/listar.txt"; do
  if grep -qF "$W2" "$f" || grep -qF "abandon abandon" "$f"; then die "una frase aparece en $f"; fi
done
if $C logs --no-color | grep -qF "$W2"; then die "la frase aparece en los registros de los nodos"; fi
ok "confirmada en 151; tras otro reinicio n4 ve 1.5 QTIC y el historial; ninguna salida muestra la frase"
echo "== Todo bien"
