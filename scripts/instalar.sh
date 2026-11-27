#!/usr/bin/env bash
# Compila en release e instala:
#   - dak, dakd y dak-statusline en ~/.local/bin (WSL);
#   - dak-win.exe en %LOCALAPPDATA%\Dak\ (Windows), compilado con scripts/win-build.sh.
#   - la integración de shell (bloques por comando): copia dak.zsh y dak.bash a
#     ~/.local/share/dak/ y añade UNA línea al final de ~/.zshrc y ~/.bashrc, bajo un comentario
#     marcador (no se duplica). Antes de tocar un rc crea su copia `<rc>.antes-de-dak` (una vez).
#   - al final, si hay un demonio dakd en marcha, lo RELEVA (`dakd relevar`): se reemplaza a sí mismo por el
#     binario nuevo sin cerrar las sesiones. Un demonio antiguo que no sabe relevarse NO se toca: se avisa.
# Variables: DAK_BIN (destino WSL), DAK_WIN_DESTINO (ruta WSL de %LOCALAPPDATA%\Dak),
#            DAK_SIN_WIN=1 (omite la parte de Windows), DAK_SOLO_SHELL=1 (solo la integración
#            de shell, sin compilar), DAK_SIN_COMPILAR=1 (usa los binarios ya hechos en DAK_BIN_ORIGEN,
#            por defecto target/release), DAK_SIN_RELEVO=1 (no releva el demonio),
#            DAK_CARACTERISTICAS (características de cargo de dak-win, separadas por comas; por defecto ninguna.
#            `icono-claude` usa el logotipo de Claude si pones tu propio recursos/claude.svg).
# Códigos de salida (todo lo anterior al relevo ya está instalado cuando sale con 3 a 7):
#   0  todo bien (demonio relevado y comprobado, o no había demonio);
#   1  fallo de instalación;
#   3  el demonio en marcha es antiguo y hay que reiniciarlo una vez (cierra las sesiones); no se toca;
#   4  el relevo del demonio falló o no se pudo comprobar (el demonio puede seguir con la versión anterior);
#   5  el demonio se relevó pero no corre la compilación recién instalada (corre desde otra ruta o el binario no cambió);
#   6  hay un demonio pero no responde (detenido con SIGSTOP o atascado): no se toca ni se mata;
#   7  el puerto del demonio lo tiene otro programa y no hay demonio.
# Deshacer la integración:
#   sed -i '/^# dak: integración de shell/,+1d' ~/.zshrc ~/.bashrc && rm -f ~/.local/share/dak/dak.zsh ~/.local/share/dak/dak.bash
set -euo pipefail
raiz="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

MARCADOR='# dak: integración de shell (bloques por comando); borra estas dos líneas para quitarla'

# Añade la línea de integración al rc `$1` (script `$2`), una sola vez y con copia de respaldo.
integrar_rc() {
  local rc="$1" script="$2"
  local linea="[ -n \"\$DAK_PANE_ID\" ] && [ -r ~/.local/share/dak/$script ] && . ~/.local/share/dak/$script || true"
  if [ -e "$rc" ] && grep -qF -- "# dak: integración de shell" "$rc"; then
    echo "ya integrado: $rc"
    return 0
  fi
  if [ -e "$rc" ] && [ ! -e "$rc.antes-de-dak" ]; then
    cp -p "$rc" "$rc.antes-de-dak"
    echo "copia de respaldo: $rc.antes-de-dak"
  fi
  # Si el archivo no acaba en salto de línea, se añade para no pegar el comentario a la última línea.
  if [ -s "$rc" ] && [ -n "$(tail -c1 "$rc")" ]; then
    echo >> "$rc"
  fi
  printf '%s\n%s\n' "$MARCADOR" "$linea" >> "$rc"
  echo "integrado: $rc"
}

instalar_shell() {
  local datos="${HOME}/.local/share/dak"
  mkdir -p "$datos"
  install -m 644 "$raiz/scripts/integracion/dak.zsh" "$datos/dak.zsh"
  install -m 644 "$raiz/scripts/integracion/dak.bash" "$datos/dak.bash"
  integrar_rc "$HOME/.zshrc" dak.zsh
  integrar_rc "$HOME/.bashrc" dak.bash
}

# Borra los `dak-win.exe.viejo*` de instalaciones anteriores que ya no estén en uso. Windows no deja borrar un exe
# en marcha: si el `rm` falla, ese sigue en uso y se deja para la próxima instalación.
limpiar_exes_viejos() {
  local win="$1" f
  for f in "$win"/dak-win.exe.viejo "$win"/dak-win.exe.viejo-*; do
    [ -e "$f" ] || continue
    if rm -f "$f" 2>/dev/null && [ ! -e "$f" ]; then
      echo "borrado el exe viejo $(basename "$f")"
    else
      echo "el exe viejo $(basename "$f") sigue en uso; se borrará en otra instalación"
    fi
  done
}

# Instala el exe `$1` en la carpeta `$2` (ruta de WSL). Windows no deja sobrescribir un exe en uso, pero sí
# renombrarlo: si la ventana está abierta, el exe viejo se aparta con un nombre ÚNICO (`dak-win.exe.viejo-<n>`,
# aunque ya haya otro apartado que siga en uso) y el nuevo vale al reabrir la ventana.
instalar_exe_win() {
  local exe="$1" win="$2"
  mkdir -p "$win"
  limpiar_exes_viejos "$win"
  if ! cp -f "$exe" "$win/dak-win.exe.nuevo" 2>/dev/null; then
    echo "no pude escribir en $win" >&2
    return 1
  fi
  if ! mv -f "$win/dak-win.exe.nuevo" "$win/dak-win.exe" 2>/dev/null; then
    local n=1
    while [ -e "$win/dak-win.exe.viejo-$n" ]; do n=$((n + 1)); done
    if mv -f "$win/dak-win.exe" "$win/dak-win.exe.viejo-$n" 2>/dev/null; then
      echo "el exe en uso se apartó como dak-win.exe.viejo-$n"
    fi
  fi
  if [ ! -e "$win/dak-win.exe" ] || [ -e "$win/dak-win.exe.nuevo" ]; then
    if ! mv -f "$win/dak-win.exe.nuevo" "$win/dak-win.exe" 2>/dev/null; then
      echo "no pude escribir $win/dak-win.exe (¿la ventana está abierta? ciérrala y repite)" >&2
      return 1
    fi
  fi
  echo "instalado $win/dak-win.exe"
}

# Releva el demonio en marcha con el `dakd` recién instalado (`$1`): se reemplaza por el binario nuevo sin cerrar
# las sesiones. Devuelve 0 (relevado o no había demonio), 3 (demonio antiguo: hay que reiniciarlo una vez; NO se
# toca), 4 (el relevo falló o no se pudo comprobar), 5 (el demonio se relevó pero no corre la compilación recién
# instalada: corre desde otra ruta o el binario no cambió), 6 (hay un demonio pero no responde) o 7 (el puerto lo tiene
# otro programa). Nunca hay un mensaje de éxito sin comprobar: `dakd relevar`
# pregunta al demonio qué compilación corre y la compara con la del binario instalado.
relevar_demonio() {
  local dakd="$1" salida rc=0
  shift
  salida="$("$dakd" relevar "$@" 2>&1)" || rc=$?
  case "$rc" in
    0)
      echo "demonio actualizado sin cerrar sesiones${salida:+ ($salida)}"
      return 0 ;;
    10)
      echo "no hay demonio en marcha: arrancará con la versión nueva al abrir la ventana"
      return 0 ;;
    11)
      echo "hay que reiniciar el demonio una vez (cierra las sesiones): el que está en marcha es antiguo y no sabe relevarse." >&2
      echo "  No se ha tocado. Ciérralas cuando te venga bien, mata dakd (pkill -x dakd) y abre la ventana: desde ahí, nunca más." >&2
      return 3 ;;
    12)
      echo "${salida:-sigue la versión anterior}" >&2
      echo "  Las sesiones no se han tocado; el demonio no corre la compilación recién instalada." >&2
      return 5 ;;
    13)
      echo "hay un demonio en marcha pero no responde (¿detenido con SIGSTOP o atascado?): ${salida:-sin detalle}" >&2
      echo "  No se ha tocado ni matado y las sesiones siguen dentro. Reanúdalo (kill -CONT) o reinícialo y repite: dakd relevar" >&2
      return 6 ;;
    14)
      echo "el puerto del demonio lo tiene otro programa y no hay demonio: ${salida:-sin detalle}" >&2
      return 7 ;;
    *)
      echo "el relevo del demonio falló o no se pudo comprobar (mira dakd.log; el demonio puede seguir con la versión anterior): ${salida:-sin detalle}" >&2
      return 4 ;;
  esac
}

# Carpeta donde cargo deja los binarios de `--release` (respeta CARGO_TARGET_DIR y `build.target-dir`); DAK_BIN_ORIGEN manda.
directorio_salida() {
  if [ -n "${DAK_BIN_ORIGEN:-}" ]; then
    printf '%s\n' "$DAK_BIN_ORIGEN"
    return 0
  fi
  local t
  t="$(cargo metadata --format-version 1 --no-deps 2>/dev/null | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')"
  printf '%s\n' "${t:-target}/release"
}

# Imprime, uno por línea, los argumentos de cargo que piden las características de DAK_CARACTERISTICAS (nada si no hay).
# Solo se aceptan nombres de característica (letras, cifras, `-`, `_`) separados por comas: lo demás es un error.
argumentos_caracteristicas() {
  local c="${DAK_CARACTERISTICAS:-}"
  [ -n "$c" ] || return 0
  case "$c" in
    *[!A-Za-z0-9,_-]*|,*|*,|*,,*|-*)
      echo "DAK_CARACTERISTICAS='$c' no es válida: nombres de características separados por comas (letras, cifras, - y _)" >&2
      return 2 ;;
  esac
  printf '%s\n%s\n' --features "$c"
}

# Comprueba antes de compilar nada lo que hace falta y, si falta algo, lo cuenta todo junto (con cómo arreglarlo) y
# devuelve 1. Requisitos: WSL; Rust en WSL (`cargo`) salvo con DAK_SIN_COMPILAR=1; y, salvo con DAK_SIN_WIN=1, `rsync`,
# `cmd.exe` (interoperabilidad con Windows), Rust para Windows (`cargo.exe`, objetivo x86_64-pc-windows-msvc) y las
# Build Tools de Visual Studio con el componente de C++ (se buscan con vswhere.exe). DAK_SIN_COMPROBAR=1 lo salta.
# Para pruebas: DAK_PROC_VERSION, CARGO_EXE y DAK_VSWHERE cambian dónde se mira.
comprobar_requisitos() {
  [ "${DAK_SIN_COMPROBAR:-0}" = "1" ] && return 0
  [ "${DAK_SOLO_SHELL:-0}" = "1" ] && return 0
  local falta=()
  if [ -z "${WSL_DISTRO_NAME:-}" ] && ! grep -qiE 'microsoft|wsl' "${DAK_PROC_VERSION:-/proc/version}" 2>/dev/null; then
    falta+=("WSL: este script va dentro de WSL2 (una terminal de tu distribución de Linux en Windows). Instálalo con «wsl --install» en PowerShell.")
  fi
  if [ "${DAK_SIN_COMPILAR:-0}" != "1" ] && ! command -v cargo >/dev/null 2>&1; then
    falta+=("Rust en WSL (cargo): instálalo en WSL con «curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh» (rustup) y abre una terminal nueva.")
  fi
  if [ "${DAK_SIN_WIN:-0}" != "1" ]; then
    command -v rsync >/dev/null 2>&1 || falta+=("rsync: la ventana se compila copiando las fuentes a Windows con rsync. Instálalo (p. ej. «sudo apt install rsync»).")
    local cargo_exe="${CARGO_EXE:-}" usuario
    if [ -z "$cargo_exe" ]; then
      if command -v cmd.exe >/dev/null 2>&1; then
        usuario="$(cd /mnt/c 2>/dev/null && cmd.exe /c 'echo %USERNAME%' 2>/dev/null | tr -d '\r' | tail -n 1)"
        [ -n "$usuario" ] && [ "$usuario" != '%USERNAME%' ] && cargo_exe="/mnt/c/Users/$usuario/.cargo/bin/cargo.exe"
      else
        falta+=("cmd.exe: WSL no encuentra los programas de Windows (interoperabilidad desactivada o PATH sin /mnt/c/Windows/System32).")
      fi
    fi
    if [ -n "$cargo_exe" ] && [ ! -x "$cargo_exe" ]; then
      falta+=("Rust para Windows (cargo.exe, no lo encuentro en $cargo_exe): instala rustup en Windows (https://rustup.rs) con el objetivo x86_64-pc-windows-msvc; con otra ruta, define CARGO_EXE.")
    elif [ -z "$cargo_exe" ] && command -v cmd.exe >/dev/null 2>&1; then
      falta+=("Rust para Windows (cargo.exe): no pude saber tu usuario de Windows; define CARGO_EXE con la ruta de cargo.exe.")
    fi
    local vswhere="${DAK_VSWHERE:-/mnt/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe}"
    if [ ! -x "$vswhere" ] || [ -z "$("$vswhere" -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>/dev/null | tr -d '\r')" ]; then
      falta+=("Build Tools de Visual Studio con «Desarrollo para el escritorio con C++» (el enlazador de Rust en Windows): instálalas desde https://visualstudio.microsoft.com/visual-cpp-build-tools/")
    fi
  fi
  [ "${#falta[@]}" -eq 0 ] && return 0
  echo "instalar.sh: faltan requisitos (no se ha compilado ni instalado nada):" >&2
  local f
  for f in "${falta[@]}"; do echo "  - $f" >&2; done
  echo "  (DAK_SIN_WIN=1 omite la ventana; DAK_SIN_COMPROBAR=1 se salta esta comprobación)" >&2
  return 1
}

# Con DAK_PRUEBA=1 (las pruebas del repo) el script se niega a tocar nada que no esté en una carpeta de prueba: HOME, DAK_BIN,
# XDG_RUNTIME_DIR y, si no se omite la parte de Windows, DAK_WIN_DESTINO deben estar definidos y su ruta RESUELTA (`realpath -m`)
# colgar de /tmp. Si falta o apunta
# fuera, FALLA (código 2) antes de escribir nada: una prueba nunca debe instalar en el HOME real.
comprobar_entorno_de_prueba() {
  [ "${DAK_PRUEBA:-0}" = "1" ] || return 0
  local fallo=0 v resuelta
  # Se compara la ruta RESUELTA (sin `..` ni enlaces simbólicos): `/tmp/../dev/shm/x` y un enlace dentro de /tmp que apunte
  # fuera empiezan por /tmp pero escriben fuera.
  _en_tmp() {
    [ -n "${1:-}" ] || return 1
    resuelta="$(realpath -m -- "$1" 2>/dev/null)" || return 1
    case "$resuelta" in /tmp/*|/var/tmp/*) return 0 ;; *) return 1 ;; esac
  }
  for v in HOME DAK_BIN XDG_RUNTIME_DIR; do
    _en_tmp "${!v:-}" || { echo "DAK_PRUEBA=1: $v='${!v:-}' (resuelve a '${resuelta:-}') no está en una carpeta de prueba (/tmp): no se instala nada" >&2; fallo=1; }
  done
  if [ "${DAK_SIN_WIN:-0}" != "1" ]; then
    _en_tmp "${DAK_WIN_DESTINO:-}" || { echo "DAK_PRUEBA=1: DAK_WIN_DESTINO='${DAK_WIN_DESTINO:-}' (resuelve a '${resuelta:-}') no está en una carpeta de prueba (/tmp): no se instala nada" >&2; fallo=1; }
  fi
  # El relevo consulta el dakd del puerto de la configuración (el real, si HOME fuera el real): con DAK_PRUEBA=1 solo se
  # intenta con un puerto de prueba explícito (DAK_PUERTO_PRUEBA, un número).
  case "${DAK_PUERTO_PRUEBA:-0}" in
    *[!0-9]*) echo "DAK_PRUEBA=1: DAK_PUERTO_PRUEBA='${DAK_PUERTO_PRUEBA}' no es un número de puerto: no se instala nada" >&2; fallo=1 ;;
  esac
  [ "$fallo" = "0" ] || exit 2
}

principal() {
  comprobar_entorno_de_prueba
  comprobar_requisitos || exit 2
  if [ "${DAK_SOLO_SHELL:-0}" = "1" ]; then
    instalar_shell
    return 0
  fi
  local destino="${DAK_BIN:-$HOME/.local/bin}" origen
  cd "$raiz"
  if [ "${DAK_SIN_COMPILAR:-0}" != "1" ]; then
    cargo build --release --workspace
  fi
  origen="$(directorio_salida)"
  mkdir -p "$destino"
  local b
  for b in dak dakd dak-statusline; do
    # install escribe a un nombre temporal y renombra: funciona aunque el binario esté en uso
    install -m 755 "$origen/$b" "$destino/$b"
    echo "instalado $destino/$b"
  done

  instalar_shell

  if [ "${DAK_SIN_WIN:-0}" != "1" ]; then
    # Se valida antes de compilar nada (la sustitución de procesos no propaga el código de salida).
    argumentos_caracteristicas >/dev/null || return 1
    local car=()
    mapfile -t car < <(argumentos_caracteristicas)
    "$raiz/scripts/win-build.sh" build ${car[@]+"${car[@]}"}
    local exe="${DAK_TARGET_WIN:-/mnt/c/dak-target}/release/dak-win.exe" win
    if [ -n "${DAK_WIN_DESTINO:-}" ]; then
      win="$DAK_WIN_DESTINO"
    else
      # %LOCALAPPDATA% de Windows, en ruta de WSL (cmd.exe desde /mnt/c evita el aviso de ruta UNC)
      local local_appdata
      local_appdata="$(cd /mnt/c && cmd.exe /c 'echo %LOCALAPPDATA%' 2>/dev/null | tr -d '\r' | tail -n1)"
      win="$(wslpath -u "$local_appdata")/Dak"
    fi
    instalar_exe_win "$exe" "$win" || return 1
  fi

  # Lo último: con todo lo demás ya instalado, el demonio se releva (o se avisa de que no puede).
  if [ "${DAK_SIN_RELEVO:-0}" != "1" ]; then
    local rc=0
    if [ "${DAK_PRUEBA:-0}" = "1" ]; then
      if [ -z "${DAK_PUERTO_PRUEBA:-}" ]; then
        echo "DAK_PRUEBA=1: no se intenta el relevo del demonio (haría falta DAK_PUERTO_PRUEBA con el puerto de un dakd de prueba)"
        return 0
      fi
      relevar_demonio "$destino/dakd" --puerto "$DAK_PUERTO_PRUEBA" || rc=$?
    else
      relevar_demonio "$destino/dakd" || rc=$?
    fi
    return "$rc"
  fi
}

# Con `source` solo se definen las funciones (las pruebas las usan); ejecutado, instala.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  principal
fi
