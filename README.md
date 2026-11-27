# Dak

**Dak: centro de control para Claude Code en Windows.**

Dak reúne en una sola ventana todas tus sesiones de [Claude Code](https://docs.claude.com/en/docs/claude-code/overview): qué proyecto tiene cada una, cuál está trabajando y cuál te necesita, cuánto contexto y cuánto plan llevan gastado, qué hacen sus subagentes. Cada sesión corre en una terminal normal dentro de la ventana, así que sigues trabajando como siempre; Dak solo pone orden y te avisa.

> **Dak es un proyecto independiente: no está afiliado a Anthropic ni cuenta con su respaldo.** Claude y Claude Code son marcas de Anthropic.

> **Estado: versión temprana (0.1.0).** Cambia sin avisar y quedan aristas. Se desarrolla y se ha probado en una sola máquina (Windows 11, compilación 26200, con WSL 2.7); Windows 10 y otras distribuciones de WSL no se han probado. Solo Windows + WSL2 por ahora. Lee [seguridad](docs/seguridad.md) y [privacidad](#privacidad) antes de usarlo con trabajo que no quieras arriesgar.

## Inicio rápido

Cinco pasos, de una máquina limpia a tu primera sesión en Dak. Todo se hace en una terminal de **WSL** salvo lo que diga «en Windows».

**1. Requisitos.** `scripts/instalar.sh` los comprueba antes de compilar nada, los cuenta todos juntos y sale con un mensaje si falta alguno:

| Qué | Dónde | Cómo |
|---|---|---|
| WSL2 con una distribución (bash o zsh) | Windows | `wsl --install` en PowerShell |
| Claude Code (`claude` en tu `PATH`) | WSL | [instrucciones de Anthropic](https://docs.claude.com/en/docs/claude-code/overview) |
| Rust (`cargo`) | WSL | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh` |
| `rsync` | WSL | `sudo apt install rsync` (o el de tu distribución) |
| Rust para Windows (`cargo.exe`, objetivo `x86_64-pc-windows-msvc`) | Windows | [rustup.rs](https://rustup.rs) |
| Build Tools de Visual Studio con «Desarrollo para el escritorio con C++» | Windows | [Visual C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) |
| `~/.local/bin` en el `PATH` | WSL | añade `export PATH="$HOME/.local/bin:$PATH"` a tu `~/.bashrc` o `~/.zshrc` |

La ventana se compila con el `cargo.exe` de Windows: copia las fuentes a `C:\dak-src` y compila ahí (el resultado queda en `C:\dak-target`). **Esa carpeta se sobrescribe en cada compilación**: si ya existe y no es de Dak (no tiene el marcador `.dak-src` que crea el script ni una copia anterior de Dak), el script se detiene sin tocarla; con otra ruta, `DAK_SRC_WIN=/mnt/c/otra-carpeta`. Una GPU con su controlador al día evita [problemas de rendimiento](#si-va-lenta).

**2. Clonar.**

```sh
git clone https://github.com/dakte-dev/dak
cd dak
```

**3. Instalar** (la primera vez compila la ventana y tarda varios minutos):

```sh
scripts/instalar.sh
```

Esto compila `dak`, `dakd` y `dak-statusline` y los copia a `~/.local/bin`; instala la integración de shell (copia `dak.zsh` y `dak.bash` a `~/.local/share/dak/` y añade **una línea** a `~/.zshrc` y `~/.bashrc`, con copia `*.antes-de-dak`); compila la ventana y la copia a `%LOCALAPPDATA%\Dak\dak-win.exe`; y, si ya había un `dakd` en marcha, lo releva por el nuevo sin cerrar tus sesiones. Abre una terminal nueva después para que cargue la integración.

> **Aviso de Windows.** `dak-win.exe` **no está firmado**. La primera vez, SmartScreen puede mostrar «Windows protegió tu PC»: «Más información» → «Ejecutar de todos modos». Lo compilas tú desde estas fuentes, así que puedes revisar lo que ejecutas.

**4. Conectar Claude Code.**

```sh
dak instalar
```

Escribe `~/.config/dak/claude-settings.json` y te cuenta qué contiene, dónde está y cómo deshacerlo (`dak desinstalar`). Sin este paso Dak abre tus sesiones pero no recibe nada de ellas: la ventana te lo recuerda en la barra vacía. Detalles en [cómo conecta con Claude Code](#cómo-conecta-con-claude-code).

**5. Abrir Dak y añadir un proyecto.**

```sh
cd ~/proyectos/mi-tienda
dak proyecto añadir     # añade esta carpeta como proyecto
dak                     # abre la ventana
```

En unos segundos el proyecto sale en la barra. Un clic te pide confirmación y abre `claude` en esa carpeta, ya conectado a Dak. (También puedes pulsar **Abrir configuración** en la barra vacía y escribir el proyecto a mano: ver [configurar proyectos](#configurar-proyectos).)

## Qué verás

![Dak con tres proyectos de ejemplo: uno trabajando, uno que te necesita y uno quieto](docs/img/dak.png)

- **A la izquierda, tus proyectos** con el estado de cada sesión en vivo (*trabajando*, *te necesita*, *quieta*), el modelo y, bajo «Otras sesiones», las que arrancaste fuera de Dak. Clic derecho en una de ellas → **Guardar como proyecto**.
- **En el centro, la terminal** de la sesión enfocada (pestañas y paneles divididos con los [atajos](#atajos)); bajo ella, la **franja** con el contexto usado, el gasto estimado y los límites del plan de 5 h y 7 d.
- **A la derecha, el flujo** de la sesión: tus pedidos, las herramientas que usa, los subagentes y sus resultados.
- Además: vista previa de imágenes y código al pasar el ratón, enlaces clicables, bloques por comando, retomar conversaciones recientes de un proyecto, y qué pesa cada proyecto en disco con limpieza de cachés conocidas (con confirmación; nunca borra tu código).

La captura es de un `dakd` de prueba con datos inventados (proyectos, sesiones y cifras no son reales), y los colores del indicador del agente se ajustaron a mano en la imagen (no es una captura sin retocar). Todo lo que depende de un gestor de tareas propio (qué te espera, avisos, pedidos entre proyectos) es **opcional**: ver [fuentes externas](docs/fuentes-externas.md).

## Configurar proyectos

Dak lee `~/.config/dak/config.toml`. Un proyecto es una carpeta donde se abre Claude Code:

```toml
[[proyecto]]
nombre = "Mi tienda"
slug = "tienda"                          # opcional: se deduce del nombre
carpeta = "~/proyectos/tienda"
abrir = ["claude"]                       # opcional; es el valor por defecto
retomar = ["claude", "--resume", "{id}"] # opcional; es el valor por defecto
```

Los proyectos se añaden a mano, con `dak proyecto añadir [carpeta]` o desde la ventana (clic derecho en una sesión de «Otras sesiones» → **Guardar como proyecto**). Dak añade el bloque al final del archivo sin tocar tus comentarios y los cambios se ven en unos segundos.

Abrir un proyecto **siempre** pide confirmación en la ventana. La orden `abrir` se ejecuta sin que ningún shell interprete sus argumentos, y `{id}` solo acepta un uuid. El nombre del grupo (por defecto «Proyectos») se cambia con `[ui] nombre_grupo = "Clientes"`. Todas las opciones: [docs/configuracion.md](docs/configuracion.md).

## Atajos

| Atajo | Acción |
|---|---|
| `Ctrl+Shift+T` | pestaña nueva |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` | dividir a la derecha / abajo |
| `Ctrl+Shift+W` | cerrar el panel |
| `Ctrl+1` … `Ctrl+9` | ir a la pestaña |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | pestaña siguiente / anterior |
| `Alt+←↑↓→` | mover el foco entre paneles |
| `Ctrl+Shift+B` | mostrar u ocultar la barra lateral |
| `Ctrl+Shift+L` | mostrar u ocultar el panel de flujo |
| `Ctrl+Shift+K` | buscar proyecto |
| `Ctrl+Shift+P` | elegir tema |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | copiar / pegar |
| `Menú` o `Mayús+F10` | menú contextual de la fila enfocada |

Los atajos con `Ctrl` a secas se dejan a Claude Code y al shell.

## Temas

Dak noche, Dak claro, Nord, Gruvbox oscuro, Catppuccin Mocha y Solarized claro. `Ctrl+Shift+P` abre el selector (con vista previa; `Esc` cancela). El tema elegido se recuerda.

## Cómo conecta con Claude Code

Dak no modifica la configuración de Claude Code. `dak instalar` escribe **un solo archivo**, `~/.config/dak/claude-settings.json` (otro destino: `[instalar] archivo`), que contiene únicamente:

- `statusLine`: el comando `~/.local/bin/dak-statusline`, que reenvía a Dak lo que Claude Code le pasa (modelo, contexto, límites) y pinta una línea corta;
- `hooks`: nueve eventos (`SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `SubagentStart`, `SubagentStop`, `Notification`, `Stop`, `SessionEnd`) que hacen un `POST` a `http://127.0.0.1:47100/hook`;
- `env`: `CLAUDE_CODE_ENABLE_TELEMETRY=1` y las variables `OTEL_*` (incluida `OTEL_LOG_TOOL_DETAILS=1`) para que la telemetría OpenTelemetry de **las sesiones abiertas desde Dak** —métricas de coste y registros de uso de herramientas— vaya a `http://127.0.0.1:47100`, el demonio local, y así se vea el gasto; y la señal `DAK_GESTIONADO=1`. Si ya tienes un destino propio (`OTEL_EXPORTER_OTLP_ENDPOINT` en tu entorno o en `~/.claude/settings.json`), `dak instalar` te lo avisa: esas sesiones usarían el de Dak. **`dak instalar --sin-telemetria`** escribe el archivo sin esas variables: Dak sigue funcionando con los hooks y la línea de estado, pero el gasto puede no verse.

Claude Code no lee ese archivo solo: tiene que arrancar con `--settings <archivo>`. Dak lo hace por ti en dos sitios:

1. **Proyectos:** al abrir o retomar un proyecto cuya orden es `claude`, Dak añade `--settings <archivo>` (sin shell, con la ruta comprobada) siempre que el archivo exista. Si tu orden ya trae su propio `--settings`, se respeta, no se duplica y queda un aviso en el registro de `dakd`. Una orden que no sea `claude` no se toca.
2. **Consolas de la ventana:** dentro de un panel de Dak, la integración de shell define una función `claude` que hace `command claude --settings <archivo> "$@"` si el archivo existe y no pasaste ya `--settings`. Así una sesión que abres a mano en una consola también informa. `DAK_SIN_ENVOLTORIO=1` la desactiva, `DAK_AJUSTES` cambia el archivo y un alias tuyo de `claude` manda sobre ella. Fuera de Dak no cambia nada.

**Deshacerlo:** `dak desinstalar` quita ese archivo (solo si lo escribió Dak; si le falta `DAK_GESTIONADO` lo deja como está) y desde ese momento Dak deja de añadir `--settings`. Las sesiones ya abiertas siguen con él hasta que las cierres. Dak nunca toca `~/.claude/settings.json`.

La integración de shell se quita borrando las dos líneas que añadió a `~/.zshrc` y `~/.bashrc` (el comentario «# dak: integración de shell» y la línea que le sigue):

```sh
sed -i '/^# dak: integración de shell/,+1d' ~/.zshrc ~/.bashrc
rm -f ~/.local/share/dak/dak.zsh ~/.local/share/dak/dak.bash
```

## Privacidad

**Todo es local.** Dak no tiene servidor, cuenta, telemetría propia ni conexión a internet.

- `dakd` escucha solo en `127.0.0.1:47100` (rechaza cualquier petición con `Origin` o con un `Host` que no sea el loopback) y en un socket Unix de tu usuario con permisos `0600`. El único tráfico de red es el de Claude Code con su servicio de siempre.
- **Qué lee**: lo que Claude Code le envía por los hooks y la status line (identificador de sesión, carpeta, modelo, herramientas usadas con un resumen corto, las primeras palabras de tu último pedido —solo en memoria—, costes); la salida de `claude agents --json`; de `~/.claude/projects`, tamaños y fechas de las conversaciones y, para «Retomar», el título de las recientes (primeros 64 KB, 80 caracteres); `~/.claude/teams` y `tasks` (nombres y conteos) si usas equipos de agentes.
- **Qué no lee**: el contenido de tus conversaciones, tus archivos (salvo la vista previa de lo que señalas con el ratón: imágenes y código bajo tu carpeta personal, `/mnt/<letra>` o `/tmp`; nunca archivos ocultos, `.env`, claves ni `settings*.json`) ni tus credenciales.
- **Qué escribe**: `~/.config/dak/config.toml` (solo cuando tú lo pides: añadir proyecto), el archivo de ajustes de `dak instalar`, el estado de la ventana en `%LOCALAPPDATA%\Dak\estado.json` y un registro corto en `~/.local/state/dak`. La limpieza de disco solo ejecuta herramientas conocidas (`cargo clean`, vaciar la caché de npm...) tras tu confirmación.

Más detalle en [docs/seguridad.md](docs/seguridad.md).

## Si va lenta

Dak pinta con la GPU. Si Windows no tiene un **controlador gráfico** que funcione (el «Adaptador de pantalla básico de Microsoft», una máquina virtual sin aceleración o un controlador estropeado), usa el pintado por software y consume mucha CPU: la ventana lo avisa con el texto «pintado por software: sin aceleración gráfica». **Revisa el controlador gráfico**: instala o actualiza el del fabricante de tu tarjeta (NVIDIA, AMD, Intel) y reinicia.

## El logotipo de Claude

El logotipo de Claude es de Anthropic y **no se distribuye** con Dak: por defecto las sesiones de Claude llevan un icono de agente propio. Si quieres el logotipo en tu copia, descárgalo de los [recursos de prensa de Anthropic](https://www.anthropic.com/press-kit), guárdalo como `crates/dak-win/recursos/claude.svg` y compila con `DAK_CARACTERISTICAS=icono-claude scripts/instalar.sh`. Revisa antes las condiciones de uso del logotipo; no redistribuyas binarios con él.

## Variables del instalador

`DAK_SRC_WIN` (carpeta de fuentes de Windows, por defecto `/mnt/c/dak-src`), `DAK_BIN` (destino de los binarios de WSL), `DAK_SIN_WIN=1` (omite la ventana y sus requisitos), `DAK_SOLO_SHELL=1` (solo la integración de shell), `DAK_SIN_COMPILAR=1` (usa binarios ya hechos), `DAK_SIN_RELEVO=1` (no releva el demonio), `DAK_SIN_COMPROBAR=1` (se salta la comprobación de requisitos), `DAK_CARACTERISTICAS` (características de cargo de la ventana).

## Desinstalar

```sh
dak desinstalar                                                        # quita el archivo de ajustes de Claude Code
pkill -x dakd; rm -f ~/.local/bin/dak ~/.local/bin/dakd ~/.local/bin/dak-statusline
sed -i '/^# dak: integración de shell/,+1d' ~/.zshrc ~/.bashrc
rm -f ~/.local/share/dak/dak.zsh ~/.local/share/dak/dak.bash
rm -rf ~/.config/dak ~/.local/state/dak
```

Y borra la carpeta `%LOCALAPPDATA%\Dak` de Windows (y `C:\dak-src` y `C:\dak-target`, la copia de fuentes y la compilación). Si tu `~/.zshrc` o `~/.bashrc` tenían copia, está junto al original como `*.antes-de-dak`.

## Más

- [Configuración](docs/configuracion.md) · [Fuentes externas](docs/fuentes-externas.md) · [Arquitectura](docs/arquitectura.md) · [Seguridad](docs/seguridad.md)
- [Contribuir](CONTRIBUTING.md) · [Licencia MIT](LICENSE) · [Licencias de terceros](LICENSES-THIRD-PARTY.md)
- English: [README.en.md](README.en.md)
