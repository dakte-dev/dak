#!/usr/bin/env bash
# Prueba de los requisitos que scripts/instalar.sh comprueba antes de compilar (WSL, Rust, rsync y, para la ventana,
# cargo.exe de Windows y las Build Tools de Visual Studio). Con programas falsos en un PATH propio; no instala nada.
set -uo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)" || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "${tmp:?}"' EXIT
fallos=0
ok() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FALLA $1"; fallos=1; fi; }
# shellcheck source=../instalar.sh
. "$raiz/scripts/instalar.sh"
set +e

mkdir -p "$tmp/bin"
falso() { printf '#!/bin/sh\n%s\n' "${2:-exit 0}" > "$tmp/bin/$1"; chmod +x "$tmp/bin/$1"; }
# Los programas que usa la propia comprobación (grep, cat...) salen del sistema; los que se comprueban, de $tmp/bin.
SIS="$(dirname "$(command -v grep)")"
for p in grep cat tr tail sed realpath dirname; do ln -sf "$(command -v $p)" "$tmp/bin/$p"; done
falso cargo; falso rsync; falso cmd.exe 'echo usuario'
falso vswhere 'echo "C:\\VS"'; falso cargo.exe
corre() { ( PATH="$tmp/bin" "$@" ) ; }

base=(env -i PATH="$tmp/bin" HOME="$tmp" WSL_DISTRO_NAME=Debian DAK_VSWHERE="$tmp/bin/vswhere" CARGO_EXE="$tmp/bin/cargo.exe" DAK_PROC_VERSION=/nonexistent)
ejecutar() { # variables extra... ; imprime la salida de comprobar_requisitos
  "${base[@]}" "$@" "$BASH" -c ". '$raiz/scripts/instalar.sh'; set +e; comprobar_requisitos" 2>&1
}

salida="$(ejecutar)"; rc=$?
ok "con todo lo necesario no dice nada y sale bien" "$([ $rc = 0 ] && [ -z "$salida" ]; echo $?)"

salida="$(ejecutar DAK_FUERA_DE_WSL=1 WSL_DISTRO_NAME=)"; rc=$?
ok "fuera de WSL falla y lo dice" "$([ $rc != 0 ] && grep -q 'WSL' <<<"$salida"; echo $?)"

rm -f "$tmp/bin/cargo"
salida="$(ejecutar)"; rc=$?
ok "sin Rust (cargo) falla con el modo de instalarlo" "$([ $rc != 0 ] && grep -q 'Rust' <<<"$salida" && grep -q 'rustup' <<<"$salida"; echo $?)"
ok "y si usas binarios ya compilados no hace falta cargo" "$(ejecutar DAK_SIN_COMPILAR=1 >/dev/null; echo $?)"
falso cargo

rm -f "$tmp/bin/rsync"
salida="$(ejecutar)"; rc=$?
ok "sin rsync falla y lo dice" "$([ $rc != 0 ] && grep -q 'rsync' <<<"$salida"; echo $?)"
falso rsync

salida="$(ejecutar CARGO_EXE="$tmp/no-existe/cargo.exe")"; rc=$?
ok "sin Rust para Windows (cargo.exe) falla y dice qué instalar" "$([ $rc != 0 ] && grep -q 'cargo.exe' <<<"$salida" && grep -q 'x86_64-pc-windows-msvc' <<<"$salida"; echo $?)"

falso vswhere 'exit 0'
salida="$(ejecutar)"; rc=$?
ok "sin las Build Tools de Visual Studio falla y lo dice" "$([ $rc != 0 ] && grep -q 'Build Tools' <<<"$salida"; echo $?)"
salida="$(ejecutar DAK_VSWHERE="$tmp/no-existe/vswhere.exe")"; rc=$?
ok "sin vswhere tampoco las encuentra" "$([ $rc != 0 ] && grep -q 'Build Tools' <<<"$salida"; echo $?)"
falso vswhere 'echo "C:\\VS"'

ok "con DAK_SIN_WIN=1 no pide nada de Windows" "$(ejecutar DAK_SIN_WIN=1 CARGO_EXE="$tmp/no-existe" DAK_VSWHERE="$tmp/no-existe" >/dev/null; echo $?)"
ok "con DAK_SIN_COMPROBAR=1 no comprueba nada" "$(ejecutar DAK_SIN_COMPROBAR=1 CARGO_EXE="$tmp/no-existe" >/dev/null; echo $?)"

# Varios fallos a la vez se cuentan todos (se arregla de una vez, no de uno en uno).
rm -f "$tmp/bin/cargo" "$tmp/bin/rsync"
salida="$(ejecutar)"
ok "cuenta todos los fallos juntos" "$(grep -q 'Rust' <<<"$salida" && grep -q 'rsync' <<<"$salida"; echo $?)"
falso cargo; falso rsync

# `instalar.sh` entero se niega antes de compilar nada (HOME de prueba, sin cargo).
rm -f "$tmp/bin/cargo"
salida="$(env -i PATH="$tmp/bin" HOME="$tmp" WSL_DISTRO_NAME=Debian DAK_PROC_VERSION=/nonexistent DAK_SIN_WIN=1 "$BASH" "$raiz/scripts/instalar.sh" 2>&1)"; rc=$?
ok "instalar.sh sale pronto con código 2 y un mensaje claro" "$([ $rc = 2 ] && grep -q 'Rust' <<<"$salida" && ! grep -q 'Compiling' <<<"$salida"; echo $?)"
exit $fallos
