# Configuración

Dak lee `~/.config/dak/config.toml` al arrancar `dakd` (y la `dak` en cada orden). **Todo es opcional**: sin archivo, o con claves que falten o estén mal escritas, se usan los valores por defecto (un archivo que no sea TOML válido se ignora entero). Los proyectos y la etiqueta del grupo se releen solos cuando el archivo cambia (cada 2 s); lo demás pide reiniciar `dakd` (`dakd relevar` lo hace sin cerrar sesiones).

`dakd --config <ruta>` usa otro archivo; `--puerto <n>` y `--estado-dir <dir>` cambian el puerto y la carpeta de estado.

## Proyectos: `[[proyecto]]`

```toml
[[proyecto]]
nombre = "Mi tienda"                       # obligatorio
carpeta = "~/proyectos/tienda"             # obligatoria; `~` es tu carpeta personal
slug = "tienda"                            # opcional: identificador corto (por defecto sale del nombre)
abrir = ["claude"]                         # opcional; por defecto ["claude"]
retomar = ["claude", "--resume", "{id}"]   # opcional; ese es el valor por defecto
```

| Clave | Qué es |
|---|---|
| `nombre` | Lo que se ve en la barra. Una entrada sin nombre o sin carpeta se ignora. |
| `carpeta` | Donde se ejecuta la orden. **Debe existir y ser una carpeta** al abrir (si no, Dak lo dice y no abre nada). El proyecto se ve en la barra aunque la carpeta falte. |
| `slug` | Identificador de la línea de órdenes (`dak <slug>`): minúsculas, cifras y guiones, hasta 40 caracteres. Se deduce del nombre (`Mi tienda` → `mi-tienda`). Si dos coinciden, el segundo recibe `-2`, el tercero `-3`... |
| `abrir` | Programa y argumentos para abrir una conversación nueva. **Cada elemento es literal**: ningún shell los interpreta. `[]` desactiva abrir para ese proyecto. |
| `retomar` | Lo mismo para retomar una conversación; `{id}` se sustituye por su uuid (se valida como uuid estricto). Debe contener `{id}`; `[]` desactiva retomar. |

Cómo se ejecutan: Dak lanza `$SHELL -lic 'exec "$@"' dak <programa> <argumentos…>` dentro de la carpeta. El shell de login solo aporta tu `PATH`; los argumentos le llegan como parámetros posicionales, así que `;`, `$(…)` o comillas dentro de un argumento no hacen nada. **Abrir un proyecto siempre pide confirmación en la ventana.**

Hasta 32 proyectos. Si hay alguno, esa lista es la fuente de la barra; si no hay ninguno y está configurada [`espacios.listar`](fuentes-externas.md), se usa esa; si no hay ninguna de las dos, la barra está vacía y explica cómo añadir proyectos.

Se añaden a mano, con `dak proyecto añadir [carpeta]` (por defecto la carpeta actual; añade el bloque al final sin tocar tus comentarios, y no repite una carpeta que ya está) o con clic derecho en una sesión de «Otras sesiones» → «Guardar como proyecto» (solo si la lista es de `config.toml`, no de una orden externa).

Para que Claude Code cuente a Dak lo que hace, Dak añade `--settings <archivo de ajustes>` a la orden de abrir y de retomar **cuando el programa es `claude`** (solo o con ruta) y el archivo existe (`dak instalar` lo crea; `[instalar] archivo` cambia cuál es). Si tu orden ya lleva `--settings`, se respeta y no se duplica (queda un aviso en el registro de `dakd`). Cualquier otro programa se ejecuta tal cual. No hace falta escribir la ruta a mano.

## Interfaz: `[ui]`

```toml
[ui]
nombre_grupo = "Proyectos"   # cómo se llama el grupo en la ventana; por defecto «Proyectos»
```

Hasta 24 caracteres. El singular se deduce quitando la «s» final (`Clientes` → `Cliente`). Los textos de la ventana no llevan artículos, para valer con cualquier etiqueta.

## Demonio

| Clave | Por defecto | Qué hace |
|---|---|---|
| `puerto` | `47100` | Puerto de `127.0.0.1` donde escucha `dakd` (hooks, status line, telemetría y la línea de órdenes). Si lo cambias, repite `dak instalar`. |
| `captura` | `false` | Guarda los cuerpos recibidos en `<estado>/capturas/*.jsonl` (para depurar; pueden contener texto de tus pedidos). |
| `editor` | `["code", "-g", "{ruta}:{linea}"]` | Orden para abrir un archivo en tu editor (Ctrl+clic en una ruta). `{ruta}` y `{linea}` se sustituyen dentro de cada argumento, sin shell. `[]` lo desactiva. |

## Fuentes y sondeos

```toml
[agentes]
listar = ["claude", "agents", "--json"]   # lo que lista las sesiones vivas

[sondeo]
agentes_s = 5     # cada cuántos segundos se pregunta por las sesiones
espacios_s = 30   # idem para espacios.listar y pedidos.listar
equipos_s = 30    # idem para los equipos de agentes nativos

[alerta]
contexto_pct = 60.0        # una sesión se considera «cara» al pasar este % de contexto…
contexto_tokens = 150000   # …o estos tokens

[conversaciones]
raiz = "~/.claude/projects"   # de aquí se miden (solo metadatos) y listan las conversaciones; "" lo desactiva

[equipos]
raiz = "~/.claude"            # de aquí solo se leen `teams` y `tasks`; "" lo desactiva

[ventana]
exe = "/mnt/c/Users/tu-usuario/AppData/Local/Dak/dak-win.exe"   # dónde está la ventana; por defecto, la de tu usuario de Windows

[espacio]
medir = true   # medición diaria automática del espacio en disco (pedirla desde la ventana funciona siempre)
carpetas_extra = []   # carpetas fuera de tu carpeta personal que también se miden (solo se miden, nunca se limpian)
```

## Orden externa (opcional)

Para conectar tu propio gestor de tareas (qué te espera en cada proyecto, avisos, pedidos entre proyectos, tarjetas de revisión). Sin ellas, nada de eso aparece. Formatos JSON y ejemplos: [fuentes-externas.md](fuentes-externas.md).

```toml
[espacios]
listar = ["mi-gestor", "resumen"]            # lista los espacios (JSON); solo se usa si no hay [[proyecto]]
abrir = ["mi-gestor", "abrir", "{slug}"]     # abre uno (`{slug}`); se ejecuta con tu shell de login

[pedidos]
listar = ["mi-gestor", "pedidos", "--json"]  # pedidos abiertos entre proyectos (JSON)
crear = ["mi-gestor", "add", "{slug}", "{titulo}"]            # crea la tarjeta de «Pedir revisión»; debe imprimir su id
nota = ["mi-gestor", "nota", "{slug}", "{id}", "{nota}"]      # (opcional) añade a esa tarjeta la lista de lo que más pesa
```

Cada orden es una lista de argumentos (se ejecuta **sin shell**, con un límite de 5–10 s); un `[]` la desactiva. Dentro de `crear` y `nota` se sustituyen `{slug}`, `{titulo}`, `{id}` y `{nota}`, siempre dentro del argumento donde estén.

Cada entrada de `carpetas_extra` es una ruta absoluta (o con `~`); si termina en `*` vale como prefijo: `"/var/tmp/cache-*"` mide cada carpeta de `/var/tmp` cuyo nombre empiece por `cache-` y sale en «Otros» como una fila.

## Instalación: `[instalar]`

```toml
[instalar]
archivo = "~/.config/dak/claude-settings.json"   # dónde escribe `dak instalar`; por defecto, ese
```

## Variables de entorno

- `DAK_ESTADO_DIR`: carpeta de estado de `dakd` (por defecto `~/.local/state/dak`).
- `DAK_DAKD`: ruta de `dakd` que usan `dak` y `dak-statusline` para arrancarlo.
- Del instalador: `DAK_BIN`, `DAK_SIN_WIN`, `DAK_SOLO_SHELL`, `DAK_SIN_COMPILAR`, `DAK_SIN_RELEVO`, `DAK_SIN_COMPROBAR`, `DAK_CARACTERISTICAS`.
- De la integración de shell (dentro de un panel de Dak): `DAK_SIN_ENVOLTORIO=1` desactiva la función `claude` que añade `--settings`; `DAK_AJUSTES` indica otro archivo de ajustes.

## La línea de órdenes

| Orden | Qué hace |
|---|---|
| `dak` | abre la ventana o la trae al frente |
| `dak status [--vivo]` | resumen en una línea / panel de texto que se refresca |
| `dak instalar [--sin-telemetria]` | escribe los ajustes de Claude Code (status line, hooks, telemetría local) y explica qué, dónde y cómo deshacerlo; avisa si ya tienes un destino `OTEL_EXPORTER_OTLP_*` propio |
| `dak desinstalar` | quita ese archivo (solo si lo escribió Dak) |
| `dak proyecto añadir [carpeta]` | añade un proyecto a `config.toml` |
| `dak <proyecto>` · `dak abrir <proyecto>` | enfoca el proyecto en la ventana o, si está cerrado, pide confirmar para abrirlo |
| `dakd relevar` | sustituye el demonio por el binario nuevo sin cerrar sesiones |
