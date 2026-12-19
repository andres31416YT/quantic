#!/usr/bin/env bash
# Levanta el monitoreo de prueba (solo regtest), comprueba que las métricas llegan a Prometheus y
# al panel de Grafana, que nada se publica fuera de 127.0.0.1 y que un nodo caído se ve como
# `quantic_up 0`, y lo baja con sus volúmenes. Necesita los puertos 9090 y 3000 libres.
# Usa la imagen quantic:regtest; si no existe, la construye.
set -euo pipefail
cd "$(dirname "$0")"
GRAFANA_PASSWORD=$(python3 -c 'import secrets; print(secrets.token_hex(16))')
export GRAFANA_PASSWORD
# Proyecto propio: no toca los volúmenes de un monitoreo que ya estuviera levantado.
C="docker compose -f docker-compose.regtest.yml -p quantic-monitoreo-prueba"
terminar() {
  local code=$?
  [ "$code" -eq 0 ] || $C logs --no-color --tail 40 || true
  $C down -v >/dev/null 2>&1 || true
}
trap terminar EXIT
die() { echo "  ✗ $*" >&2; exit 1; }
esperar() { # <descripción> <comando…>
  local que=$1; shift
  for _ in $(seq 90); do "$@" >/dev/null 2>&1 && { echo "  ✓ $que"; return; }; sleep 1; done
  die "tiempo agotado: $que"
}
# Valor de una consulta en Prometheus (vacío si no hay serie).
prom() {
  curl -fsS -G --data-urlencode "query=$1" http://127.0.0.1:9090/api/v1/query |
    python3 -c 'import json,sys; r=json.load(sys.stdin)["data"]["result"]; print(r[0]["value"][1] if r else "")'
}
vale() { [ "$(prom "$1")" = "$2" ]; }
panel() {
  curl -fsS -u "admin:$GRAFANA_PASSWORD" http://127.0.0.1:3000/api/dashboards/uid/quantic-nodo | grep -q quantic_block_height
}
# La consulta del panel, a través de Grafana y su fuente de datos.
por_grafana() {
  curl -fsS -u "admin:$GRAFANA_PASSWORD" \
    'http://127.0.0.1:3000/api/datasources/proxy/uid/quantic/api/v1/query?query=quantic_block_height' | grep -q '"3"'
}

$C up -d
DIR=rqt1qy873cx22v4r27myyg2nd5kedkx04hukksgyandurzd8ssx2v43vyc69chp77a9n3z3r0c7qrl3vu2st4musk
esperar "el nodo mina 3 bloques" $C exec -T nodo quantic-cli --network regtest \
  --datadir /home/quantic/.quantic rpc generatetoaddress 3 "\"$DIR\""
esperar "Prometheus lee quantic_up 1" vale quantic_up 1
esperar "altura 3 en Prometheus" vale quantic_block_height 3
esperar "el panel está cargado en Grafana" panel
esperar "Grafana lee la altura de Prometheus" por_grafana

# Lo publicado, solo en 127.0.0.1; el nodo y el exportador no publican nada.
for s in nodo exportador prometheus grafana; do
  docker inspect -f '{{range $p, $b := .HostConfig.PortBindings}}{{range $b}}{{.HostIp}} {{end}}{{end}}' "$($C ps -q $s)"
done | tr ' ' '\n' | sort | uniq -c | python3 -c '
import sys
v = [l.split() for l in sys.stdin if len(l.split()) == 2]
sys.exit(v != [["2", "127.0.0.1"]])' || die "hay puertos publicados fuera de 127.0.0.1"
echo "  ✓ solo Prometheus y Grafana publicados, en 127.0.0.1"

# SIGSTOP: el nodo deja de responder sin soltar la red que comparte con el exportador.
$C pause nodo >/dev/null
esperar "nodo sin respuesta: quantic_up 0" vale quantic_up 0
$C unpause nodo >/dev/null
esperar "el nodo vuelve: quantic_up 1" vale quantic_up 1
echo "Todo bien: el monitoreo de prueba funciona."
