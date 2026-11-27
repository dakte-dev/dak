#!/usr/bin/env bash
# Prueba de scripts/win-build.sh (con un cargo.exe falso): solo sobrescribe una carpeta de fuentes que sea suya, y de
# scripts/instalar.sh: la carpeta de salida respeta CARGO_TARGET_DIR. Todo en /tmp; no toca nada real.
set -uo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)" || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "${tmp:?}"' EXIT
fallos=0
ok() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FALLA $1"; fallos=1; fi; }

printf '#!/bin/sh\necho "CARGO.EXE $* en $PWD"\n' > "$tmp/cargo.exe"
chmod +x "$tmp/cargo.exe"
wb() { CARGO_EXE="$tmp/cargo.exe" DAK_SRC_WIN="$1" "$raiz/scripts/win-build.sh" "${@:2}" 2>&1; }

# 1. Una carpeta que no existe: se crea, lleva el marcador y se copian las fuentes.
d="$tmp/nueva"
salida="$(wb "$d" check)"; rc=$?
ok "carpeta nueva: compila" "$([ $rc = 0 ] && grep -q 'CARGO.EXE check' <<<"$salida"; echo $?)"
ok "carpeta nueva: lleva el marcador .dak-src" "$([ -f "$d/.dak-src" ]; echo $?)"
ok "carpeta nueva: copia Cargo.toml y los crates" "$([ -f "$d/Cargo.toml" ] && [ -f "$d/crates/dak-win/Cargo.toml" ]; echo $?)"

# 2. Con marcador: lo que sobra dentro de crates/ se quita (así la copia es exacta).
echo x > "$d/crates/sobra.txt"
wb "$d" check >/dev/null
ok "con marcador: se sincroniza (borra lo que sobra en crates/)" "$([ ! -e "$d/crates/sobra.txt" ]; echo $?)"

# 3. Una carpeta ajena (existe, sin marcador y sin fuentes de Dak): se aborta sin tocar nada.
a="$tmp/ajena"; mkdir -p "$a/crates"; echo mio > "$a/crates/mio.txt"; echo mio > "$a/Cargo.toml"
salida="$(wb "$a" check)"; rc=$?
ok "carpeta ajena: aborta con un mensaje claro" "$([ $rc != 0 ] && grep -q '.dak-src' <<<"$salida"; echo $?)"
ok "carpeta ajena: no se borra ni se cambia nada" "$([ "$(cat "$a/crates/mio.txt")" = mio ] && [ "$(cat "$a/Cargo.toml")" = mio ] && [ ! -e "$a/.dak-src" ]; echo $?)"
ok "carpeta ajena: no llegó a compilar" "$(! grep -q 'CARGO.EXE' <<<"$salida"; echo $?)"

# 4. Una copia hecha por una versión anterior (tiene crates/dak-win): se reconoce y se le pone el marcador.
v="$tmp/vieja"; mkdir -p "$v/crates/dak-win"; echo x > "$v/crates/dak-win/Cargo.toml"; echo x > "$v/crates/viejo.txt"
wb "$v" check >/dev/null; rc=$?
ok "copia anterior de Dak: se reconoce, se le pone el marcador y se sincroniza" "$([ $rc = 0 ] && [ -f "$v/.dak-src" ] && [ ! -e "$v/crates/viejo.txt" ]; echo $?)"

# 5. Una carpeta vacía que ya existe vale.
mkdir "$tmp/vacia"
wb "$tmp/vacia" check >/dev/null
ok "carpeta vacía existente: vale y recibe el marcador" "$([ -f "$tmp/vacia/.dak-src" ]; echo $?)"

# 6. instalar.sh busca los binarios donde cargo los deja (CARGO_TARGET_DIR).
. "$raiz/scripts/instalar.sh"
set +e
r="$(cd "$raiz" && CARGO_TARGET_DIR="$tmp/salida" directorio_salida)"
ok "directorio_salida respeta CARGO_TARGET_DIR" "$([ "$r" = "$tmp/salida/release" ]; echo $?)"
r="$(cd "$raiz" && unset CARGO_TARGET_DIR && directorio_salida)"
ok "sin CARGO_TARGET_DIR es <repo>/target/release" "$(case "$r" in */target/release) echo 0;; *) echo 1;; esac)"
r="$(cd "$raiz" && DAK_BIN_ORIGEN=/x/y directorio_salida)"
ok "DAK_BIN_ORIGEN manda" "$([ "$r" = /x/y ]; echo $?)"
exit $fallos
