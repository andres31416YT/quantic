#!/usr/bin/env bash
# Intercambio atómico QTIC↔BTC de punta a punta, con dos regtest efímeros en esta máquina
# (bitcoind y quanticd en 127.0.0.1, sin pares, en una carpeta temporal que se borra al final).
# Sigue docs/intercambio-btc.md con la CLI real:
#   1. Alicia (tiene QTIC, quiere BTC) genera la preimagen y bloquea QTIC en un HTLC
#      (quantic-cli htlc crear + enviar), que vence más tarde;
#   2. Bob (tiene BTC) bloquea BTC en un HTLC P2WSH con OP_SIZE 32 OP_EQUALVERIFY, que vence antes;
#   3a. una preimagen de 33 bytes no pasa por OP_SIZE 32 (y pasaría sin él: control);
#   3. Alicia cobra en Bitcoin (una preimagen equivocada no pasa) y así publica la preimagen;
#   4. Bob la saca del testigo de Bitcoin y cobra en Quantic (quantic-cli htlc cobrar);
#   5. otro HTLC de Bitcoin que nadie cobra: el reembolso no vale antes de `vence` y sí después.
# Uso: BITCOIN_BIN=/ruta/a/bitcoin/bin scripts/intercambio-btc-regtest.sh
# (Bitcoin Core 32.1 en CI; ver .github/workflows/intercambio-btc.yml). No arranca ninguna red
# pública: regtest, puertos de 127.0.0.1, datos PRUEBA-NO-USAR.
set -euo pipefail
cd "$(dirname "$0")/.."

BITCOIN_BIN=${BITCOIN_BIN:-}
BTCD="${BITCOIN_BIN:+$BITCOIN_BIN/}bitcoind"
BTCCLI="${BITCOIN_BIN:+$BITCOIN_BIN/}bitcoin-cli"
command -v "$BTCD" >/dev/null || { echo "falta bitcoind (BITCOIN_BIN)" >&2; exit 1; }

T=$(mktemp -d)
PIDS=()
cleanup() {
  local code=$?
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
  for p in "${PIDS[@]}"; do wait "$p" 2>/dev/null || true; done
  if [ "$code" -ne 0 ]; then
    echo "--- quanticd ---"; tail -n 40 "$T/q.log" 2>/dev/null || true
    echo "--- bitcoind ---"; tail -n 40 "$T/btc/regtest/debug.log" 2>/dev/null || true
  fi
  rm -rf "$T"
}
trap cleanup EXIT
ok() { echo "  ✓ $*"; }
die() { echo "  ✗ $*" >&2; exit 1; }
py() { python3 -I scripts/intercambio_btc.py "$@"; }
# Campo de un JSON por stdin: el texto tal cual, o JSON si no es texto.
jq_() { python3 -I -c "import json,sys; v=json.load(sys.stdin)$1; print(v if isinstance(v,str) else json.dumps(v))"; }

# Puertos libres de 127.0.0.1.
puerto() { python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
BTC_RPC=$(puerto); Q_RPC=$(puerto); Q_P2P=$(puerto)

echo "== Compilando quanticd y quantic-cli"
cargo build -q -p quantic-node -p quantic-cli
QD=target/debug/quanticd
CLI=target/debug/quantic-cli

echo "== Arrancando bitcoind regtest (127.0.0.1:$BTC_RPC) y quanticd regtest (127.0.0.1:$Q_RPC)"
mkdir -p "$T/btc"
# Sin P2P: -listen=0 (bitcoind rechaza -bind junto con -listen=0), sin semillas ni pares.
"$BTCD" -regtest -datadir="$T/btc" -rpcport="$BTC_RPC" \
  -rpcbind=127.0.0.1 -rpcallowip=127.0.0.1 -listen=0 -connect=0 -dnsseed=0 -fixedseeds=0 \
  -fallbackfee=0.0002 -txindex=1 -printtoconsole=0 &
PIDS+=($!)
cat >"$T/q.toml" <<EOF
network = 'regtest'
datadir = '$T/q'
listen = '127.0.0.1:$Q_P2P'
rpc_listen = '127.0.0.1:$Q_RPC'
dnsseed = false
fixedseeds = false
EOF
"$QD" --config "$T/q.toml" >"$T/q.log" 2>&1 &
PIDS+=($!)

btc() { "$BTCCLI" -regtest -datadir="$T/btc" -rpcport="$BTC_RPC" "$@"; }
q() { "$CLI" --network regtest --rpc "http://127.0.0.1:$Q_RPC" --datadir "$T/q" "$@"; }
qrpc() { q rpc "$@" | jq_ "['result']"; }

for _ in $(seq 1 120); do btc getblockchaininfo >/dev/null 2>&1 && break; sleep 0.5; done
for _ in $(seq 1 120); do q rpc getblockchaininfo >/dev/null 2>&1 && break; sleep 0.5; done
btc getblockchaininfo >/dev/null || die "bitcoind no arrancó"
q rpc getblockchaininfo >/dev/null || die "quanticd no arrancó"

# Frases de PRUEBA (vectores públicos de BIP-39): PRUEBA-NO-USAR.
printf '%s\n' "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art" >"$T/alicia"
printf '%s\n' "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote" >"$T/bob"
chmod 600 "$T/alicia" "$T/bob"
DIR_ALICIA=$(q address --frase-archivo "$T/alicia" --sin-nodo 2>/dev/null)
DIR_BOB=$(q address --frase-archivo "$T/bob" --sin-nodo 2>/dev/null)

echo "== Fondos: 105 bloques de QTIC para Alicia, 101 de BTC para Bob"
qrpc generatetoaddress 105 "$DIR_ALICIA" >/dev/null
btc -named createwallet wallet_name=bob >/dev/null
btc -named createwallet wallet_name=alicia >/dev/null
BTC_BOB=$(btc -rpcwallet=bob getnewaddress)
btc generatetoaddress 101 "$BTC_BOB" >/dev/null
ok "saldos listos"

echo "== 1. Alicia: preimagen y HTLC de QTIC (vence en 1000 bloques ≈ 33 h)"
H=$(q htlc secreto --archivo "$T/preimagen-alicia" 2>/dev/null | sed -n 's/^hash_sha256: //p')
[ ${#H} -eq 64 ] || die "hash de la preimagen"
KA=$(q htlc llave --indice 0 --cuenta 1 --frase-archivo "$T/alicia")
KB=$(q htlc llave --indice 0 --cuenta 1 --frase-archivo "$T/bob")
PUNTA=$(qrpc getblockchaininfo | jq_ "['blocks']")
VENCE_Q=$((PUNTA + 1000))
# Un vencimiento demasiado cerca (≤ max_reorg_depth) se rechaza.
if q htlc crear --receptor "$KB" --emisor "$KA" --hash "$H" --vence $((PUNTA + 20)) \
  --salida "$T/corto.json" >/dev/null 2>&1; then die "aceptó un vencimiento de 20 bloques"; fi
ADDR_Q=$(q htlc crear --receptor "$KB" --emisor "$KA" --hash "$H" --vence "$VENCE_Q" \
  --salida "$T/htlc-qtic.json" 2>/dev/null)
TX_Q=$(echo si | q enviar "$ADDR_Q" 2 --frase-archivo "$T/alicia" 2>/dev/null | tail -n 1)
qrpc generatetoaddress 21 "$DIR_ALICIA" >/dev/null
C_Q=$(jq_ "['commitment']" <"$T/htlc-qtic.json")
N_Q=""
for n in 0 1; do
  O=$(qrpc gettxout "$TX_Q" "$n")
  if [ "$O" != "null" ] && [ "$(echo "$O" | jq_ "['commitment']")" = "$C_Q" ]; then N_Q=$n; fi
done
[ -n "$N_Q" ] || die "no se encontró la salida del HTLC de QTIC"
ok "2 QTIC bloqueados en $ADDR_Q ($TX_Q:$N_Q, 21 confirmaciones)"

echo "== 2. Bob: comprueba el HTLC de QTIC y bloquea 1 BTC (vence en 50 bloques ≈ 8 h, 25 h antes)"
# Bob rehace la dirección con los mismos datos antes de pagar.
ADDR_Q2=$(q htlc crear --receptor "$KB" --emisor "$KA" --hash "$H" --vence "$VENCE_Q" \
  --salida "$T/htlc-qtic-bob.json" 2>/dev/null)
[ "$ADDR_Q2" = "$ADDR_Q" ] || die "Bob llega a otra dirección"
LA=$(py llave); LB=$(py llave)
PUB_A=$(echo "$LA" | jq_ "['pub']"); PRIV_A=$(echo "$LA" | jq_ "['priv']")
PUB_B=$(echo "$LB" | jq_ "['pub']"); PRIV_B=$(echo "$LB" | jq_ "['priv']")
ALTURA_BTC=$(btc getblockcount)
VENCE_B=$((ALTURA_BTC + 50))
HB=$(py crear "$H" "$VENCE_B" "$PUB_A" "$PUB_B")
SCRIPT_B=$(echo "$HB" | jq_ "['script']"); ADDR_B=$(echo "$HB" | jq_ "['address']")
echo "$SCRIPT_B" | grep -q "^6382012088a820$H" || die "el script no empieza con OP_IF OP_SIZE 32 OP_EQUALVERIFY OP_SHA256 <H>"
TX_B=$(btc -rpcwallet=bob sendtoaddress "$ADDR_B" 1.0)
btc generatetoaddress 6 "$BTC_BOB" >/dev/null
N_B=$(btc getrawtransaction "$TX_B" true | python3 -I -c "
import json,sys
t=json.load(sys.stdin)
print([o['n'] for o in t['vout'] if o['scriptPubKey'].get('address')=='$ADDR_B'][0])")
ok "1 BTC bloqueado en $ADDR_B ($TX_B:$N_B)"

echo "== 3a. Preimagen de 33 bytes: OP_SIZE 32 la rechaza (Quantic solo acepta 32)"
# Control: el mismo HTLC sin OP_SIZE 32 sí aceptaría la preimagen de 33 bytes, así que el rechazo
# viene de OP_SIZE 32. Ninguna de estas tx se envía.
PRE33=$(printf '%066x' 33)
H33=$(python3 -I -c "import hashlib; print(hashlib.sha256(bytes.fromhex('$PRE33')).hexdigest())")
for modo in crear crear-sin-size-control; do
  HX=$(py "$modo" "$H33" "$VENCE_B" "$PUB_A" "$PUB_B")
  SC=$(echo "$HX" | jq_ "['script']"); AD=$(echo "$HX" | jq_ "['address']")
  TXX=$(btc -rpcwallet=bob sendtoaddress "$AD" 0.1)
  btc generatetoaddress 1 "$BTC_BOB" >/dev/null
  NX=$(btc getrawtransaction "$TXX" true | python3 -I -c "
import json,sys
t=json.load(sys.stdin)
print([o['n'] for o in t['vout'] if o['scriptPubKey'].get('address')=='$AD'][0])")
  SPK_X=$(btc -rpcwallet=alicia getaddressinfo "$(btc -rpcwallet=alicia getnewaddress)" | jq_ "['scriptPubKey']")
  CX=$(py cobrar "$SC" "$TXX" "$NX" 10000000 "$PRIV_A" "$PRE33" "$SPK_X" 2000 | jq_ "['hex']")
  R=$(btc testmempoolaccept "[\"$CX\"]")
  if [ "$modo" = crear ]; then
    echo "$R" | grep -q '"allowed": false' || die "OP_SIZE 32 no rechazó una preimagen de 33 bytes"
    ok "con OP_SIZE 32: preimagen de 33 bytes rechazada ($(echo "$R" | jq_ "[0].get('reject-reason','')"))"
  else
    echo "$R" | grep -q '"allowed": true' || { echo "$R"; die "el control sin OP_SIZE tendría que aceptarla"; }
    ok "control sin OP_SIZE 32: la habría aceptado (por eso es obligatorio)"
  fi
done

echo "== 3. Alicia cobra el BTC y publica la preimagen"
SPK_A=$(btc -rpcwallet=alicia getaddressinfo "$(btc -rpcwallet=alicia getnewaddress)" | jq_ "['scriptPubKey']")
PRE=$(tr -d '\n' <"$T/preimagen-alicia")
MALA=$(py cobrar "$SCRIPT_B" "$TX_B" "$N_B" 100000000 "$PRIV_A" "$(printf '%064x' 7)" "$SPK_A" 2000 | jq_ "['hex']")
btc testmempoolaccept "[\"$MALA\"]" | grep -q '"allowed": false' || die "aceptó una preimagen equivocada"
ok "una preimagen equivocada no pasa"
COBRO_B=$(py cobrar "$SCRIPT_B" "$TX_B" "$N_B" 100000000 "$PRIV_A" "$PRE" "$SPK_A" 2000 | jq_ "['hex']")
btc testmempoolaccept "[\"$COBRO_B\"]" | grep -q '"allowed": true' || {
  btc testmempoolaccept "[\"$COBRO_B\"]"; die "bitcoind no acepta el cobro"; }
TXC_B=$(btc sendrawtransaction "$COBRO_B")
btc generatetoaddress 1 "$BTC_BOB" >/dev/null
ok "Alicia cobró 0.99998 BTC ($TXC_B)"

echo "== 4. Bob saca la preimagen de Bitcoin y cobra en Quantic"
btc getrawtransaction "$TXC_B" true | jq_ "['vin'][0]['txinwitness'][1]" >"$T/preimagen-bob"
chmod 600 "$T/preimagen-bob"
[ "$(tr -d '\n' <"$T/preimagen-bob")" = "$PRE" ] || die "la preimagen del testigo no coincide"
TXC_Q=$(echo si | q htlc cobrar "$T/htlc-qtic-bob.json" --utxo "$TX_Q:$N_Q" \
  --preimagen-archivo "$T/preimagen-bob" --a "$DIR_BOB" --indice 0 --cuenta 1 \
  --frase-archivo "$T/bob" 2>/dev/null | tail -n 1)
qrpc generatetoaddress 1 "$DIR_ALICIA" >/dev/null
V=$(qrpc gettxout "$TXC_Q" 0 | jq_ "['value']")
[ "$V" -gt 199000000 ] || die "Bob no cobró en Quantic ($V)"
# Y Alicia vería la misma preimagen en la tx de Bob.
BLQ=$(qrpc getbestblockhash)
q htlc extraer-preimagen "$T/htlc-qtic.json" --tx "$TXC_Q" --bloque "$BLQ" --salida "$T/pre-q" 2>/dev/null
[ "$(tr -d '\n' <"$T/pre-q")" = "$PRE" ] || die "extraer-preimagen en Quantic"
ok "Bob cobró $V quanta ($TXC_Q); intercambio completo"

echo "== 5. Reembolso en Bitcoin: no antes de vencer, sí después"
VENCE_R=$(($(btc getblockcount) + 10))
HR=$(py crear "$H" "$VENCE_R" "$PUB_A" "$PUB_B")
SCRIPT_R=$(echo "$HR" | jq_ "['script']"); ADDR_R=$(echo "$HR" | jq_ "['address']")
TX_R=$(btc -rpcwallet=bob sendtoaddress "$ADDR_R" 0.5)
btc generatetoaddress 1 "$BTC_BOB" >/dev/null
N_R=$(btc getrawtransaction "$TX_R" true | python3 -I -c "
import json,sys
t=json.load(sys.stdin)
print([o['n'] for o in t['vout'] if o['scriptPubKey'].get('address')=='$ADDR_R'][0])")
SPK_B=$(btc -rpcwallet=bob getaddressinfo "$BTC_BOB" | jq_ "['scriptPubKey']")
REEMB=$(py reembolsar "$SCRIPT_R" "$TX_R" "$N_R" 50000000 "$PRIV_B" "$SPK_B" 2000 "$VENCE_R" | jq_ "['hex']")
btc testmempoolaccept "[\"$REEMB\"]" | grep -q '"allowed": false' || die "aceptó un reembolso antes de vencer"
ok "antes de vencer, no"
btc generatetoaddress $((VENCE_R - $(btc getblockcount))) "$BTC_BOB" >/dev/null
btc testmempoolaccept "[\"$REEMB\"]" | grep -q '"allowed": true' || {
  btc testmempoolaccept "[\"$REEMB\"]"; die "bitcoind no acepta el reembolso vencido"; }
btc sendrawtransaction "$REEMB" >/dev/null
ok "después de vencer, sí"

echo "== Todo bien"
