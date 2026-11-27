#!/usr/bin/env bash
# Compila y prueba `dak-win` (la ventana de Windows) con el cargo.exe de Windows desde WSL.
#
# cargo.exe falla con rutas UNC (\\wsl.localhost\...), asi que el workspace se copia con rsync a
# C:\dak-src (por /mnt/c/dak-src) y se compila alli. El target va a C:\dak-target para no mezclarlo
# con el de Linux. Solo se sincroniza lo que hace falta: manifiestos y crates.
#
# ATENCIÓN: esa carpeta de fuentes se SOBRESCRIBE en cada ejecución (rsync --delete dentro de `crates/`). Por eso solo
# se usa si no existe, está vacía o es de Dak (contiene el marcador `.dak-src`, que crea este script, o una copia
# hecha por una versión anterior, con `crates/dak-win`). Si existe y es de otra cosa, el script se detiene sin tocarla:
# elige otra con DAK_SRC_WIN.
#
# Uso:
#   scripts/win-build.sh [build] [args de cargo]   release de dak-win -> C:\dak-target\release\dak-win.exe
#   scripts/win-build.sh test [args de cargo]      pruebas de dak-win en Windows (con GPUI)
#   scripts/win-build.sh check [args de cargo]     cargo check de dak-win
# Variables: CARGO_EXE (ruta de cargo.exe), DAK_SRC_WIN (copia de fuentes, ruta WSL de C:\dak-src).
set -euo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if [ -z "${CARGO_EXE:-}" ]; then
  # Usuario de Windows: se saca de cmd.exe (desde /mnt/c para que no avise de rutas UNC); ultima linea.
  usuario_win="$(cd /mnt/c && cmd.exe /c 'echo %USERNAME%' 2>/dev/null | tr -d '\r' | tail -n 1)"
  [ -n "$usuario_win" ] && [ "$usuario_win" != '%USERNAME%' ] || { echo "no pude obtener el usuario de Windows (defina CARGO_EXE)" >&2; exit 1; }
  cargo_exe="/mnt/c/Users/$usuario_win/.cargo/bin/cargo.exe"
else
  cargo_exe="$CARGO_EXE"
fi
destino="${DAK_SRC_WIN:-/mnt/c/dak-src}"

[ -x "$cargo_exe" ] || { echo "no encuentro cargo.exe en $cargo_exe (variable CARGO_EXE)" >&2; exit 1; }
if [ -e "$destino" ] && [ ! -e "$destino/.dak-src" ]; then
  if [ ! -d "$destino" ]; then
    echo "win-build: $destino existe y no es una carpeta; elige otra con DAK_SRC_WIN" >&2
    exit 1
  fi
  # Vacía, o una copia hecha por una versión anterior de este script: se adopta. Otra cosa: no se toca.
  if [ -n "$(ls -A -- "$destino")" ] && [ ! -f "$destino/crates/dak-win/Cargo.toml" ]; then
    echo "win-build: $destino existe y no parece una copia de fuentes de Dak (falta el marcador .dak-src): no la toco." >&2
    echo "  Esa carpeta se sobrescribe en cada compilación. Usa otra con DAK_SRC_WIN, o bórrala tú." >&2
    exit 1
  fi
fi
mkdir -p "$destino"
: > "$destino/.dak-src"
cd "$raiz"
rsync -a --delete -R --exclude target Cargo.toml Cargo.lock crates "$destino/"

cd "$destino"
# wsl.exe no pasa variables al proceso de Windows salvo las listadas en WSLENV.
# Una carpeta de compilación por carpeta de fuentes: si dos copias (ramas distintas) comparten
# C:\dak-target, cargo puede dar por buena la compilación de la otra rama y el exe sale mezclado.
if [ "$destino" = /mnt/c/dak-src ]; then
  export CARGO_TARGET_DIR='C:\dak-target'
else
  export CARGO_TARGET_DIR="C:\\dak-target-$(basename "$destino")"
fi
export WSLENV="CARGO_TARGET_DIR${WSLENV:+:$WSLENV}"

orden="${1:-build}"
[ $# -gt 0 ] && shift
case "$orden" in
  build) "$cargo_exe" build --release -p dak-win "$@" ;;
  test)  "$cargo_exe" test -p dak-win "$@" ;;
  check) "$cargo_exe" check -p dak-win "$@" ;;
  *) echo "uso: $0 [build|test|check] [args de cargo]" >&2; exit 2 ;;
esac
