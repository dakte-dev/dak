# Arquitectura

Dak son dos programas que hablan por un socket: un **demonio** en WSL que sabe todo lo que pasa y sostiene tus terminales, y una **ventana** en Windows que solo dibuja.

```
 Windows                              WSL2 (Linux)
┌──────────────┐  wsl.exe -e dakd puente   ┌────────────────────────────────────────┐
│  dak-win.exe │◄──── (stdin/stdout) ─────►│  dakd puente ◄──► socket Unix (0600)   │
│  GPUI + vt   │                           │                    │                   │
└──────────────┘                           │               ┌────▼─────┐             │
                                           │  claude ◄─PTY─┤   dakd   ├─ HTTP 127.0.0.1:47100
                                           │  shell  ◄─PTY─┤          │   ▲ hooks, statusline, OTLP
                                           │               └────┬─────┘   │
                                           │   dak (CLI)  ──────┘    claude (hooks, telemetría)
                                           └────────────────────────────────────────┘
```

## Los crates

| Crate | Qué es |
|---|---|
| `dakd` | El demonio. Escucha el HTTP local (hooks, status line y telemetría de Claude Code), guarda el estado en memoria, sostiene los PTY de los paneles y sirve a la ventana por el socket. También trae `dakd puente` (el extremo de WSL de la conexión) y `dakd relevar`. |
| `dak` | La línea de órdenes: `dak`, `dak status`, `dak instalar`, `dak proyecto añadir`, `dak <proyecto>`. |
| `dak-statusline` | El comando de status line de Claude Code: reenvía a `dakd` y pinta una línea. |
| `dak-proto` | Los tipos del `Estado` que `dakd` publica (proyectos, sesiones, fuentes, interfaz). |
| `dak-trama` | El protocolo binario entre ventana y demonio: tramas `tipo + panel + carga` y el motor de secuencia que no pierde teclas al reconectar. |
| `dak-win` | La ventana de Windows ([GPUI](https://github.com/zed-industries/zed) + `alacritty_terminal` para el emulador). Fuera de Windows compila a un `main` vacío para que `cargo test --workspace` valga en Linux. |

## El demonio

- **Una sola fuente de verdad.** Los hooks de Claude Code (`POST /hook`), la status line (`POST /statusline`) y la telemetría OTLP (`/v1/metrics`, `/v1/logs`) llegan a un servidor HTTP propio, sin dependencias, con topes de tamaño y de tiempo. Cada cuerpo se interpreta en un `Cambio` y se aplica a un almacén en memoria; de ahí sale el `Estado` que se empuja a la ventana (como mucho una vez por segundo, y solo si cambió).
- **Sondeos**: `claude agents --json` (sesiones vivas), la medida de las conversaciones, los equipos de agentes nativos y, si los configuras, tus [fuentes externas](fuentes-externas.md). Cada uno falla por separado: el estado de cada fuente va en el `Estado` y la ventana lo enseña.
- **Los terminales viven en el demonio**, no en la ventana. Cerrar la ventana no cierra tus sesiones: al volver, se reengancha a los mismos paneles con su historial.
- **Relevo (`dakd relevar`).** El demonio puede sustituirse por un binario nuevo con `execve` sin soltar los PTY ni los sockets: vuelca su estado a un `memfd`, cede los descriptores y, si el nuevo no arranca, vuelve atrás. Así `scripts/instalar.sh` actualiza Dak con tus sesiones abiertas.
- **Proyectos por configuración** (`proyectos.rs`): la lista de `config.toml` es una fuente más de espacios; abrir y retomar arman la orden sin shell para los argumentos.

## La ventana

- Habla el protocolo de `dak-trama` por el puente. No sabe nada de Claude Code: dibuja el `Estado` (la barra, la franja de cada sesión, el flujo) y la rejilla de cada panel.
- `alacritty_terminal` interpreta los bytes de cada PTY; GPUI los pinta. El ritmo de repintado se adapta al coste medido, con un modo aparte para cuando Windows pinta por software.
- La lógica (qué se ve, qué hace cada tecla, el menú, los paneles de espacio y de esperas...) está en módulos **puros**, sin GPUI, que se prueban en Linux. Solo el dibujo y la ventana (`lateral`, `ventana`, `panel`, `rejilla`...) son específicos de Windows.

## Cómo se habla

El protocolo (`dak-trama`) es de tramas `[tipo u8][panel u32][largo u32][carga]`, con JSON en la carga de casi todo. Tipos de ventana a demonio: abrir/cerrar/redimensionar paneles, datos de teclado, lectura de archivos para la vista previa, abrir en el editor, pedir esperas / ruta de Windows / espacio en disco / pesos / limpieza / revisión / proyecto. De demonio a ventana: salida de los paneles con crédito (para no inundarla), `Estado`, `Flujo` de la sesión suscrita y las respuestas a cada petición. Es tolerante: los campos nuevos se ignoran y los tipos desconocidos cierran la conexión.

## Probar

`cargo test --workspace` corre todo en Linux (más de mil pruebas: unitarias, de integración con un `dakd` real en un directorio temporal y de protocolo). La ventana se compila y prueba en Windows con `scripts/win-build.sh [build|test|check]`, que copia las fuentes a `C:\dak-src` y usa el `cargo.exe` de Windows.
