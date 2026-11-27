#!/usr/bin/env bash
# Prueba de la función `claude` de la integración de shell (dak.bash y dak.zsh): dentro de un panel de Dak añade
# `--settings <ajustes de Dak>` si el archivo existe y el usuario no pasó el suyo; fuera de Dak no cambia nada.
# Todo sobre un HOME temporal con un `claude` falso que imprime sus argumentos. No toca nada real.
set -uo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)" || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "${tmp:?}"' EXIT
fallos=0
ok() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FALLA $1"; fallos=1; fi; }

mkdir -p "$tmp/bin" "$tmp/.config/dak"
printf '#!/bin/sh\necho "ARGS<$*>"\n' > "$tmp/bin/claude"
chmod +x "$tmp/bin/claude"
ajustes="$tmp/.config/dak/claude-settings.json"
extra="$tmp/otros.json"
: > "$tmp/.bashrc"; : > "$tmp/.zshrc"

# $1 = shell, $2 = script de integración, resto: variables de entorno; lee la orden de stdin (una línea de shell).
correr() {
  local sh="$1" script="$2"; shift 2
  local cmd; cmd="$(cat)"
  case "$sh" in
    bash) env -i PATH="$tmp/bin:/usr/bin:/bin" HOME="$tmp" "$@" bash --norc -i -c ". '$raiz/scripts/integracion/$script'; $cmd" </dev/null 2>/dev/null ;;
    zsh)  env -i PATH="$tmp/bin:/usr/bin:/bin" HOME="$tmp" ZDOTDIR="$tmp" "$@" zsh -f -i -c ". '$raiz/scripts/integracion/$script'; $cmd" </dev/null 2>/dev/null ;;
  esac
}

for sh in bash zsh; do
  command -v "$sh" >/dev/null || { echo "salto $sh (no está instalado)"; continue; }
  s="dak.$sh"
  rm -f "$ajustes"
  r="$(echo 'claude hola' | correr "$sh" "$s" DAK_PANE_ID=3)"
  ok "$sh: sin archivo de ajustes no cambia nada" "$([ "$r" = 'ARGS<hola>' ]; echo $?)"
  : > "$ajustes"; echo '{}' > "$ajustes"
  r="$(echo 'claude hola mundo' | correr "$sh" "$s" DAK_PANE_ID=3)"
  ok "$sh: con ajustes añade --settings" "$([ "$r" = "ARGS<--settings $ajustes hola mundo>" ]; echo $?)"
  r="$(echo 'claude --settings /mio.json hola' | correr "$sh" "$s" DAK_PANE_ID=3)"
  ok "$sh: respeta el --settings del usuario" "$([ "$r" = 'ARGS<--settings /mio.json hola>' ]; echo $?)"
  r="$(echo 'claude --settings=/mio.json hola' | correr "$sh" "$s" DAK_PANE_ID=3)"
  ok "$sh: respeta --settings=…" "$([ "$r" = 'ARGS<--settings=/mio.json hola>' ]; echo $?)"
  r="$(echo 'claude hola' | correr "$sh" "$s" DAK_PANE_ID=3 DAK_SIN_ENVOLTORIO=1)"
  ok "$sh: DAK_SIN_ENVOLTORIO=1 lo desactiva" "$([ "$r" = 'ARGS<hola>' ]; echo $?)"
  r="$(echo 'claude hola' | correr "$sh" "$s")"
  ok "$sh: fuera de Dak (sin DAK_PANE_ID) no cambia nada" "$([ "$r" = 'ARGS<hola>' ]; echo $?)"
  r="$(echo 'type claude' | correr "$sh" "$s")"
  ok "$sh: fuera de Dak no define la función" "$(case "$r" in *function*|*función*) echo 1;; *) echo 0;; esac)"
  echo '{}' > "$extra"
  r="$(echo 'claude x' | correr "$sh" "$s" DAK_PANE_ID=3 DAK_AJUSTES="$extra")"
  ok "$sh: DAK_AJUSTES cambia el archivo" "$([ "$r" = "ARGS<--settings $extra x>" ]; echo $?)"
  r="$(echo 'claude x' | correr "$sh" "$s" DAK_PANE_ID=3 DAK_AJUSTES=relativo.json)"
  ok "$sh: una ruta relativa no se usa" "$([ "$r" = 'ARGS<x>' ]; echo $?)"
  r="$(echo 'claude "con espacios" '"'"'a;b'"'"'' | correr "$sh" "$s" DAK_PANE_ID=3)"
  ok "$sh: los argumentos llegan intactos" "$([ "$r" = "ARGS<--settings $ajustes con espacios a;b>" ]; echo $?)"
  # Un alias del usuario manda: la función no lo pisa.
  r="$(printf 'alias claude="echo alias-del-usuario"\n. %s/scripts/integracion/%s\nclaude z\n' "$raiz" "$s" | (cd "$tmp" && case "$sh" in bash) env -i PATH="$tmp/bin:/usr/bin:/bin" HOME="$tmp" DAK_PANE_ID=3 bash --norc -i 2>/dev/null ;; zsh) env -i PATH="$tmp/bin:/usr/bin:/bin" HOME="$tmp" ZDOTDIR="$tmp" DAK_PANE_ID=3 zsh -f -i 2>/dev/null ;; esac))"
  ok "$sh: no pisa un alias del usuario" "$(case "$r" in *alias-del-usuario*) echo 0;; *) echo 1;; esac)"
done
exit $fallos
