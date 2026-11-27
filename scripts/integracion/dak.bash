# Integración de shell de Dak para bash: señales OSC 133 (A inicio del prompt, B fin del prompt,
# C empieza la salida con la orden, D fin con su código) y OSC 7 (directorio actual).
# Solo actúa dentro de un panel de Dak ($DAK_PANE_ID), en shells interactivos y una sola vez.
case $- in *i*) ;; *) return 0 ;; esac
[ -n "$DAK_PANE_ID" ] || return 0
[ -n "${_dak_integracion:-}" ] && return 0
_dak_integracion=1

# `claude` con los ajustes de Dak: una sesión abierta a mano en esta consola también informa a Dak. Añade
# `--settings <archivo>` si el archivo existe (DAK_AJUSTES o ~/.config/dak/claude-settings.json, ruta absoluta) y
# no pasaste ya tu `--settings`. DAK_SIN_ENVOLTORIO=1 lo desactiva; un alias tuyo de `claude` manda sobre esto.
if [ "${DAK_SIN_ENVOLTORIO:-}" != 1 ] && [ "$(type -t claude)" != alias ]; then
  claude() {
    local a=${DAK_AJUSTES:-$HOME/.config/dak/claude-settings.json} x
    if [ "${DAK_SIN_ENVOLTORIO:-}" != 1 ] && [[ $a == /* ]] && [ -f "$a" ]; then
      for x in "$@"; do
        [[ $x == --settings || $x == --settings=* ]] && { command claude "$@"; return; }
      done
      command claude --settings "$a" "$@"
      return
    fi
    command claude "$@"
  }
fi
_dak_listo=0   # 1 = esperando la orden del usuario: el siguiente DEBUG es la orden
_dak_en_cmd=0
_dak_estado=0
_dak_hnum=     # número de la última entrada del historial cuando salió el prompt

# Primero en PROMPT_COMMAND: recoge $? antes que nadie y emite D.
_dak_ini() {
  _dak_estado=$?
  [ "$_dak_en_cmd" = 1 ] && printf '\e]133;D;%d\a' "$_dak_estado"
  _dak_en_cmd=0
  _dak_listo=0
  return "$_dak_estado"
}

# Último en PROMPT_COMMAND: A, OSC 7 y a partir de aquí el siguiente DEBUG es la orden.
_dak_fin() {
  printf '\e]133;A\a'
  local ruta= c i
  local LC_ALL=C
  for ((i = 0; i < ${#PWD}; i++)); do
    c=${PWD:i:1}
    case $c in
      [a-zA-Z0-9/._~-]) ruta+=$c ;;
      *) printf -v c '%%%02X' "'$c"; ruta+=$c ;;
    esac
  done
  printf '\e]7;file://%s%s\a' "${HOSTNAME}" "$ruta"
  # Con HISTCONTROL (ignorespace, ignoredups) la orden puede no entrar en el historial: se anota
  # cuál era su última entrada para saberlo en la trampa DEBUG.
  local h
  h=$(HISTTIMEFORMAT= history 1)
  [[ $h =~ ^[[:space:]]*([0-9]+) ]] && _dak_hnum=${BASH_REMATCH[1]} || _dak_hnum=
  _dak_listo=1
  return "$_dak_estado"
}

# Trampa DEBUG: la primera orden tras el prompt emite C con el texto de la orden.
_dak_debug() {
  [ "$_dak_listo" = 1 ] || return 0
  # Con una línea vacía no hay orden: el primer comando que ve la trampa es el de PROMPT_COMMAND.
  [[ $BASH_COMMAND == _dak_ini* ]] && return 0
  _dak_listo=0
  _dak_en_cmd=1
  local h
  h=$(HISTTIMEFORMAT= history 1)
  if [[ $h =~ ^[[:space:]]*([0-9]+)\*?[[:space:]]+(.*)$ ]]; then
    if [ "${BASH_REMATCH[1]}" = "$_dak_hnum" ] && [[ ${BASH_REMATCH[2]} != "$BASH_COMMAND"* ]]; then
      # La entrada no es nueva (la orden empezaba con espacio): la última es de la orden anterior.
      h=$BASH_COMMAND
    else
      h=${BASH_REMATCH[2]}
    fi
  else
    h=$BASH_COMMAND
  fi
  h=${h//[[:cntrl:]]/ }
  printf '\e]133;C;cmd=%s\a' "${h:0:1000}"
}

if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a"* ]]; then
  PROMPT_COMMAND=(_dak_ini "${PROMPT_COMMAND[@]}" _dak_fin)
else
  # Sin `;` ni espacios al final del valor previo, para no dejar `;;` (error de sintaxis).
  _dak_pc=${PROMPT_COMMAND-}
  while [[ $_dak_pc == *[\;[:space:]] ]]; do _dak_pc=${_dak_pc%?}; done
  PROMPT_COMMAND="_dak_ini${_dak_pc:+;$_dak_pc};_dak_fin"
  unset _dak_pc
fi
# B (fin del prompt) dentro de PS1, entre \[ \] para que readline no lo cuente.
PS1+='\[\e]133;B\a\]'

_dak_previa=$(trap -p DEBUG)
if [ -z "$_dak_previa" ]; then
  trap '_dak_debug' DEBUG
else
  # Ya había una trampa DEBUG: se conserva y se ejecuta después de la nuestra. `trap -p` la
  # devuelve entrecomillada para el shell: se desentrecomilla con eval (admite comillas simples).
  eval "_dak_previa=($_dak_previa)"
  _dak_debug_previa_cmd=${_dak_previa[2]}
  _dak_debug_previa() { eval "$_dak_debug_previa_cmd"; }
  trap '_dak_debug; _dak_debug_previa' DEBUG
fi
unset _dak_previa
