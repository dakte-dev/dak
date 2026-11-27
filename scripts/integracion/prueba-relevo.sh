#!/usr/bin/env bash
# Prueba de que scripts/instalar.sh con DAK_PRUEBA=1 no intenta el relevo del demonio (que miraría el /salud del dakd
# real de la máquina) salvo que se dé un puerto de prueba explícito. Con binarios falsos y todo en /tmp.
set -uo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)" || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "${tmp:?}"' EXIT
fallos=0
ok() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FALLA $1"; fallos=1; fi; }

mkdir -p "$tmp/origen" "$tmp/bin" "$tmp/run" "$tmp/home"
for b in dak dak-statusline; do printf '#!/bin/sh\nexit 0\n' > "$tmp/origen/$b"; done
# El `dakd` falso anota con qué argumentos se le llamó.
printf '#!/bin/sh\necho "$*" >> "%s/llamadas.txt"\nexit 10\n' "$tmp" > "$tmp/origen/dakd"
chmod +x "$tmp/origen/"*

instalar() { # variables extra...
  env -i PATH="/usr/bin:/bin" HOME="$tmp/home" DAK_BIN="$tmp/bin" XDG_RUNTIME_DIR="$tmp/run" WSL_DISTRO_NAME=prueba \
    DAK_PRUEBA=1 DAK_SIN_WIN=1 DAK_SIN_COMPILAR=1 DAK_BIN_ORIGEN="$tmp/origen" "$@" "$BASH" "$raiz/scripts/instalar.sh" 2>&1
}

rm -f "$tmp/llamadas.txt"
salida="$(instalar)"; rc=$?
ok "DAK_PRUEBA=1 sin puerto de prueba termina bien" "$([ $rc = 0 ]; echo $?)"
ok "y no llama a dakd (no relevo)" "$([ ! -e "$tmp/llamadas.txt" ]; echo $?)"
ok "y lo dice" "$(grep -qi 'relevo' <<<"$salida" && grep -q 'DAK_PUERTO_PRUEBA' <<<"$salida"; echo $?)"
ok "pero instala los binarios en la carpeta de prueba" "$([ -x "$tmp/bin/dakd" ] && [ -x "$tmp/bin/dak" ]; echo $?)"

rm -f "$tmp/llamadas.txt"
salida="$(instalar DAK_PUERTO_PRUEBA=47999)"; rc=$?
ok "con DAK_PUERTO_PRUEBA releva, y solo ese puerto" "$([ -f "$tmp/llamadas.txt" ] && grep -q 'relevar --puerto 47999' "$tmp/llamadas.txt" && [ "$(wc -l < "$tmp/llamadas.txt")" = 1 ]; echo $?)"
ok "un puerto de prueba que no es un número se rechaza" "$(rm -f "$tmp/llamadas.txt"; instalar DAK_PUERTO_PRUEBA='47999; x' >/dev/null; [ $? != 0 ] && [ ! -e "$tmp/llamadas.txt" ]; echo $?)"

# Sin DAK_PRUEBA (uso normal) se releva como siempre, sin puerto forzado.
rm -f "$tmp/llamadas.txt"
env -i PATH="/usr/bin:/bin" HOME="$tmp/home" DAK_BIN="$tmp/bin" WSL_DISTRO_NAME=prueba DAK_SIN_WIN=1 DAK_SIN_COMPILAR=1 DAK_BIN_ORIGEN="$tmp/origen" "$BASH" "$raiz/scripts/instalar.sh" >/dev/null 2>&1
ok "sin DAK_PRUEBA el relevo es el de siempre" "$([ -f "$tmp/llamadas.txt" ] && [ "$(cat "$tmp/llamadas.txt")" = relevar ]; echo $?)"
exit $fallos
