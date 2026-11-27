#!/usr/bin/env bash
# Prueba de cómo scripts/instalar.sh traduce DAK_CARACTERISTICAS a argumentos de cargo (sin compilar ni instalar nada).
set -uo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fallos=0
ok() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FALLA $1"; fallos=1; fi; }
# shellcheck source=../instalar.sh
. "$raiz/scripts/instalar.sh"
set +e   # instalar.sh activa `set -e`; aquí se comprueban códigos de salida a propósito

salida="$(unset DAK_CARACTERISTICAS; argumentos_caracteristicas)"
ok "sin DAK_CARACTERISTICAS no hay argumentos" "$([ -z "$salida" ]; echo $?)"

salida="$(DAK_CARACTERISTICAS=icono-claude argumentos_caracteristicas | tr '\n' ' ')"
ok "icono-claude -> --features icono-claude" "$([ "$salida" = '--features icono-claude ' ]; echo $?)"

salida="$(DAK_CARACTERISTICAS=a,b_c argumentos_caracteristicas | tr '\n' ' ')"
ok "varias separadas por comas" "$([ "$salida" = '--features a,b_c ' ]; echo $?)"

for malo in 'x; rm -rf /' 'a b' '$(id)' '../x' '-p otro' ''; do
  if [ -n "$malo" ]; then
    (DAK_CARACTERISTICAS="$malo" argumentos_caracteristicas >/dev/null 2>&1)
    ok "rechaza '$malo'" "$([ $? != 0 ]; echo $?)"
  fi
done
exit $fallos
