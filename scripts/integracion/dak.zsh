# Integración de shell de Dak para zsh: señales OSC 133 (A inicio del prompt, B fin del prompt,
# C empieza la salida con la orden, D fin con su código) y OSC 7 (directorio actual).
# Solo actúa dentro de un panel de Dak ($DAK_PANE_ID) y una sola vez por shell.
#
# No usa POWERLEVEL9K_TERM_SHELL_INTEGRATION: p10k lo lee al cargar su configuración (antes de
# esta línea), no emite D con el código ni la orden, y exigiría tocar ~/.p10k.zsh. Con ganchos
# propios registrados al final de ~/.zshrc, tras el instant prompt, no se emite nada al cargar y
# las señales no se duplican.
[[ -o interactive && -n "$DAK_PANE_ID" ]] || return 0
(( $+_dak_integracion )) && return 0
typeset -g _dak_integracion=1 _dak_en_cmd=0

# `claude` con los ajustes de Dak: una sesión abierta a mano en esta consola también informa a Dak. Añade
# `--settings <archivo>` si el archivo existe (DAK_AJUSTES o ~/.config/dak/claude-settings.json, ruta absoluta) y
# no pasaste ya tu `--settings`. DAK_SIN_ENVOLTORIO=1 lo desactiva; un alias tuyo de `claude` manda sobre esto.
if [[ ${DAK_SIN_ENVOLTORIO:-} != 1 ]] && (( ! $+aliases[claude] )); then
  claude() {
    local a=${DAK_AJUSTES:-$HOME/.config/dak/claude-settings.json} x
    if [[ ${DAK_SIN_ENVOLTORIO:-} != 1 && $a == /* && -f $a ]]; then
      for x in "$@"; do
        [[ $x == --settings || $x == --settings=* ]] && { command claude "$@"; return; }
      done
      command claude --settings "$a" "$@"
      return
    fi
    command claude "$@"
  }
fi

autoload -Uz add-zsh-hook

_dak_preexec() {
  local orden=${1//[[:cntrl:]]/ }
  printf '\e]133;C;cmd=%s\a' "${orden[1,1000]}"
  _dak_en_cmd=1
}

_dak_precmd() {
  local estado=$?
  (( _dak_en_cmd )) && printf '\e]133;D;%d\a' "$estado"
  _dak_en_cmd=0
  printf '\e]133;A\a'
  # OSC 7: file://host/ruta con los bytes fuera de [A-Za-z0-9/._~-] en %XX.
  local LC_ALL=C
  setopt localoptions extendedglob
  printf '\e]7;file://%s%s\a' "${HOST}" "${PWD//(#m)[^a-zA-Z0-9\/._~-]/%${(l:2::0:)$(( [##16] #MATCH ))}}"
  # B (fin del prompt) va dentro del propio prompt; una sola vez aunque p10k lo reescriba.
  [[ $PROMPT == *$'\e]133;B\a'* ]] || PROMPT+=$'%{\e]133;B\a%}'
}

add-zsh-hook preexec _dak_preexec
add-zsh-hook precmd _dak_precmd
