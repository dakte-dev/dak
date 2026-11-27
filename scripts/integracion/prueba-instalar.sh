#!/usr/bin/env bash
# Prueba de la instalación de la integración de shell sobre un HOME temporal (no toca el real).
set -uo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
tmp="$(mktemp -d)" || exit 1
[ -n "$tmp" ] && [ -d "$tmp" ] || exit 1
trap 'rm -rf "${tmp:?}"' EXIT
fallos=0
ok() { if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FALLA $1"; fallos=1; fi; }
printf 'export A=1\n' > "$tmp/.zshrc"
printf 'alias x=y' > "$tmp/.bashrc"   # sin salto de línea final, a propósito
HOME="$tmp" DAK_SOLO_SHELL=1 "$raiz/scripts/instalar.sh" >/dev/null
HOME="$tmp" DAK_SOLO_SHELL=1 "$raiz/scripts/instalar.sh" >/dev/null   # segunda vez: sin duplicar
ok "una sola señal en .zshrc" "$([ "$(grep -c '^# dak: integración de shell' "$tmp/.zshrc")" = 1 ]; echo $?)"
ok "una sola señal en .bashrc" "$([ "$(grep -c '^# dak: integración de shell' "$tmp/.bashrc")" = 1 ]; echo $?)"
ok "respaldo .zshrc intacto" "$([ "$(cat "$tmp/.zshrc.antes-de-dak")" = 'export A=1' ]; echo $?)"
ok "respaldo .bashrc intacto" "$([ "$(cat "$tmp/.bashrc.antes-de-dak")" = 'alias x=y' ]; echo $?)"
ok "la última línea de .bashrc es la de integración" "$([ "$(tail -n1 "$tmp/.bashrc")" = '[ -n "$DAK_PANE_ID" ] && [ -r ~/.local/share/dak/dak.bash ] && . ~/.local/share/dak/dak.bash || true' ]; echo $?)"
ok "scripts copiados" "$([ -r "$tmp/.local/share/dak/dak.zsh" ] && [ -r "$tmp/.local/share/dak/dak.bash" ]; echo $?)"
HOME="$tmp" ZDOTDIR="$tmp" zsh -i -c exit >/dev/null 2>"$tmp/e1" </dev/null
ok "zsh -i -c exit sin DAK_PANE_ID: código 0 y sin errores" "$([ $? = 0 ] && [ ! -s "$tmp/e1" ]; echo $?)"
HOME="$tmp" bash -i -c exit >/dev/null 2>"$tmp/e2" </dev/null
ok "bash -i -c exit sin DAK_PANE_ID: código 0 y sin errores" "$([ $? = 0 ] && ! grep -qvx 'exit\|bash: cannot set terminal.*\|bash: no job control.*' "$tmp/e2"; echo $?)"
HOME="$tmp" ZDOTDIR="$tmp" DAK_PANE_ID=1 zsh -i -c exit >/dev/null 2>"$tmp/e3" </dev/null
ok "zsh -i -c exit con DAK_PANE_ID: código 0 y sin errores" "$([ $? = 0 ] && [ ! -s "$tmp/e3" ]; echo $?)"
HOME="$tmp" DAK_PANE_ID=1 bash -i -c exit >/dev/null 2>"$tmp/e4" </dev/null
ok "bash -i -c exit con DAK_PANE_ID: código 0" "$?"
# Deshacer.
sed -i '/^# dak: integración de shell/,+1d' "$tmp/.zshrc" "$tmp/.bashrc"
ok "deshacer deja .zshrc como estaba" "$([ "$(cat "$tmp/.zshrc")" = 'export A=1' ]; echo $?)"
ok "deshacer deja .bashrc como estaba" "$([ "$(cat "$tmp/.bashrc")" = 'alias x=y' ]; echo $?)"
exit $fallos
