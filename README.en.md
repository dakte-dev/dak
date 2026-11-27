# Dak

**Dak: control center for Claude Code on Windows.**

Dak puts all your [Claude Code](https://docs.claude.com/en/docs/claude-code/overview) sessions in one window: which project each one belongs to, which is working and which needs you, how much context and plan they have used, what their subagents are doing. Every session runs in a regular terminal inside the window, so you keep working as usual; Dak just keeps order and tells you when something needs you.

> **Dak is an independent project: it is not affiliated with Anthropic and is not endorsed by Anthropic.** Claude and Claude Code are trademarks of Anthropic.

> **Status: early version (0.1.0).** It changes without notice and has rough edges. It is developed and has only been tried on one machine (Windows 11 build 26200 with WSL 2.7); Windows 10 and other WSL distributions are untested. Windows + WSL2 only for now. Read [security](docs/seguridad.md) and [privacy](#privacy) before using it with work you cannot risk. (The rest of the documentation is in Spanish; this README is a translation of the main one.)

## Quick start

Five steps, from a clean machine to your first session in Dak. Everything happens in a **WSL** terminal unless it says "on Windows".

**1. Requirements.** `scripts/instalar.sh` checks them before building anything, lists everything that is missing at once and exits with a message:

| What | Where | How |
|---|---|---|
| WSL2 with a distribution (bash or zsh) | Windows | `wsl --install` in PowerShell |
| Claude Code (`claude` on your `PATH`) | WSL | [Anthropic's instructions](https://docs.claude.com/en/docs/claude-code/overview) |
| Rust (`cargo`) | WSL | `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \| sh` |
| `rsync` | WSL | `sudo apt install rsync` (or your distribution's equivalent) |
| Rust for Windows (`cargo.exe`, target `x86_64-pc-windows-msvc`) | Windows | [rustup.rs](https://rustup.rs) |
| Visual Studio Build Tools with "Desktop development with C++" | Windows | [Visual C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) |
| `~/.local/bin` on your `PATH` | WSL | add `export PATH="$HOME/.local/bin:$PATH"` to `~/.bashrc` or `~/.zshrc` |

The window is built with the Windows `cargo.exe`: the sources are copied to `C:\dak-src` and built there (the result goes to `C:\dak-target`). **That folder is overwritten on every build**: if it already exists and is not Dak's (it has neither the `.dak-src` marker the script creates nor an earlier Dak copy), the script stops without touching it; use another path with `DAK_SRC_WIN=/mnt/c/other-folder`. A GPU with an up-to-date driver avoids [performance problems](#if-it-feels-slow).

**2. Clone.**

```sh
git clone https://github.com/dakte-dev/dak
cd dak
```

**3. Install** (the first run builds the window and takes several minutes):

```sh
scripts/instalar.sh
```

This builds `dak`, `dakd` and `dak-statusline` and copies them to `~/.local/bin`; installs the shell integration (copies `dak.zsh` and `dak.bash` to `~/.local/share/dak/` and adds **one line** to `~/.zshrc` and `~/.bashrc`, keeping a `*.antes-de-dak` backup); builds the window and copies it to `%LOCALAPPDATA%\Dak\dak-win.exe`; and, if a `dakd` was already running, hands over to the new one without closing your sessions. Open a new terminal afterwards so it loads the integration.

> **Windows warning.** `dak-win.exe` is **not signed**. The first time, SmartScreen may show "Windows protected your PC": "More info" → "Run anyway". You build it yourself from these sources, so you can review what you run.

**4. Connect Claude Code.**

```sh
dak instalar
```

It writes `~/.config/dak/claude-settings.json` and tells you what it contains, where it is and how to undo it (`dak desinstalar`). Without this step Dak opens your sessions but receives nothing from them: the window reminds you in the empty sidebar. Details in [how it connects to Claude Code](#how-it-connects-to-claude-code).

**5. Open Dak and add a project.**

```sh
cd ~/projects/my-shop
dak proyecto añadir     # adds this folder as a project
dak                     # opens the window
```

Within seconds the project shows up in the sidebar. One click asks for confirmation and opens `claude` in that folder, already connected to Dak. (You can also press **Abrir configuración** in the empty sidebar and write the project by hand: see [configure projects](#configure-projects).) `dak proyecto anadir`, without the tilde, works too.

## What you will see

![Dak with three example projects: one working, one that needs you and one idle](docs/img/dak.png)

- **On the left, your projects** with the live state of each session (*trabajando* = working, *te necesita* = needs you, *quieta* = idle), the model and, under "Otras sesiones", the sessions you started outside Dak. Right-click one → **Guardar como proyecto**.
- **In the middle, the terminal** of the focused session (tabs and split panes, see [shortcuts](#shortcuts)); under it, the **strip** with context used, estimated cost and the 5 h and 7 d plan limits.
- **On the right, the flow** of the session: your prompts, the tools it uses, subagents and their results.
- Also: image and code preview on hover, clickable links, per-command blocks, resuming a project's recent conversations, and what each project weighs on disk with cleanup of well-known caches (with confirmation; it never deletes your code).

The screenshot is from a test `dakd` with invented data (projects, sessions and figures are not real), and the colors of the agent indicator were adjusted by hand in the image (it is not an untouched screenshot). Anything that depends on your own task manager (what is waiting for you, notices, requests between projects) is **optional**: see [external sources](docs/fuentes-externas.md).

## Configure projects

Dak reads `~/.config/dak/config.toml`. A project is a folder where Claude Code is opened:

```toml
[[proyecto]]
nombre = "My shop"
slug = "shop"                            # optional: derived from the name
carpeta = "~/projects/shop"
abrir = ["claude"]                       # optional; this is the default
retomar = ["claude", "--resume", "{id}"] # optional; this is the default
```

(The keys are in Spanish: `nombre` = name, `carpeta` = folder, `abrir` = open, `retomar` = resume.)

Projects are added by hand, with `dak proyecto añadir [folder]`, or from the window (right-click a session under "Otras sesiones" → **Guardar como proyecto**). Dak appends the block at the end of the file without touching your comments and changes show up within seconds.

Opening a project **always** asks for confirmation in the window. The `abrir` command runs without any shell interpreting its arguments, and `{id}` only accepts a uuid. The group name (default "Proyectos") is changed with `[ui] nombre_grupo = "Clients"`. All options: [docs/configuracion.md](docs/configuracion.md) (Spanish).

## Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+Shift+T` | new tab |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` | split right / down |
| `Ctrl+Shift+W` | close pane |
| `Ctrl+1` … `Ctrl+9` | go to tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | next / previous tab |
| `Alt+←↑↓→` | move focus between panes |
| `Ctrl+Shift+B` | show or hide the sidebar |
| `Ctrl+Shift+L` | show or hide the flow panel |
| `Ctrl+Shift+K` | search projects |
| `Ctrl+Shift+P` | pick a theme |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | copy / paste |
| `Menu` or `Shift+F10` | context menu of the focused row |

Plain `Ctrl` shortcuts are left to Claude Code and the shell.

## Themes

Dak night, Dak light, Nord, Gruvbox dark, Catppuccin Mocha and Solarized light. `Ctrl+Shift+P` opens the picker (with live preview; `Esc` cancels). The chosen theme is remembered.

## How it connects to Claude Code

Dak does not modify Claude Code's configuration. `dak instalar` writes **a single file**, `~/.config/dak/claude-settings.json` (another destination: `[instalar] archivo`), containing only:

- `statusLine`: the `~/.local/bin/dak-statusline` command, which forwards to Dak what Claude Code gives it (model, context, limits) and prints a short line;
- `hooks`: nine events (`SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `SubagentStart`, `SubagentStop`, `Notification`, `Stop`, `SessionEnd`) that `POST` to `http://127.0.0.1:47100/hook`;
- `env`: `CLAUDE_CODE_ENABLE_TELEMETRY=1` and the `OTEL_*` variables (including `OTEL_LOG_TOOL_DETAILS=1`) so the OpenTelemetry data of **sessions opened from Dak** —cost metrics and tool-usage logs— goes to `http://127.0.0.1:47100`, the local daemon, which is how the spend is shown; plus the `DAK_GESTIONADO=1` mark. If you already have a destination of your own (`OTEL_EXPORTER_OTLP_ENDPOINT` in your environment or in `~/.claude/settings.json`), `dak instalar` tells you: those sessions would use Dak's. **`dak instalar --sin-telemetria`** writes the file without those variables: Dak keeps working with hooks and the status line, but the spend may not show.

Claude Code does not read that file by itself: it has to start with `--settings <file>`. Dak does that for you in two places:

1. **Projects:** when opening or resuming a project whose command is `claude`, Dak adds `--settings <file>` (no shell, path checked) as long as the file exists. If your command already carries its own `--settings`, it is respected, not duplicated, and a notice is written once to `dakd`'s log. A command that is not `claude` is left alone.
2. **Window consoles:** inside a Dak pane, the shell integration defines a `claude` function that runs `command claude --settings <file> "$@"` if the file exists and you did not pass `--settings` yourself. A session you start by hand in a console reports too. `DAK_SIN_ENVOLTORIO=1` turns it off, `DAK_AJUSTES` changes the file, and an alias of yours for `claude` takes precedence. Outside Dak nothing changes.

**To undo it:** `dak desinstalar` removes that file (only if Dak wrote it; without `DAK_GESTIONADO` it leaves it as is) and from then on Dak stops adding `--settings`. Sessions already open keep it until you close them. Dak never touches `~/.claude/settings.json`.

The shell integration is removed by deleting the two lines it added to `~/.zshrc` and `~/.bashrc` (the "# dak: integración de shell" comment and the line after it):

```sh
sed -i '/^# dak: integración de shell/,+1d' ~/.zshrc ~/.bashrc
rm -f ~/.local/share/dak/dak.zsh ~/.local/share/dak/dak.bash
```

## Privacy

**Everything is local.** Dak has no server, account, telemetry of its own or internet connection.

- `dakd` listens only on `127.0.0.1:47100` (it rejects any request with an `Origin` header or a `Host` that is not the loopback) and on a Unix socket owned by your user with `0600` permissions. The only network traffic is Claude Code's own, to its usual service.
- **What it reads**: what Claude Code sends through the hooks and the status line (session id, folder, model, tools used with a short summary, the first words of your last prompt —in memory only—, costs); the output of `claude agents --json`; from `~/.claude/projects`, sizes and dates of conversations and, for "Retomar", the title of recent ones (first 64 KB, 80 characters); `~/.claude/teams` and `tasks` (names and counts) if you use agent teams.
- **What it does not read**: the contents of your conversations, your files (except the preview of what you point at with the mouse: images and code under your home folder, `/mnt/<letter>` or `/tmp`; never hidden files, `.env`, keys or `settings*.json`) or your credentials.
- **What it writes**: `~/.config/dak/config.toml` (only when you ask: adding a project), the settings file from `dak instalar`, the window state in `%LOCALAPPDATA%\Dak\estado.json` and a short log in `~/.local/state/dak`. Disk cleanup only runs well-known tools (`cargo clean`, emptying the npm cache...) after you confirm.

More detail in [docs/seguridad.md](docs/seguridad.md) (Spanish).

## If it feels slow

Dak paints with the GPU. If Windows has no working **graphics driver** (the "Microsoft Basic Display Adapter", a virtual machine without acceleration or a broken driver), it falls back to software painting and uses a lot of CPU: the window warns with the text "pintado por software: sin aceleración gráfica". **Check your graphics driver**: install or update the one from your card's vendor (NVIDIA, AMD, Intel) and reboot.

## The Claude logo

The Claude logo is an Anthropic trademark and is **not distributed** with Dak: by default Claude sessions get Dak's own agent icon. If you want the logo in your copy, download it from [Anthropic's press kit](https://www.anthropic.com/press-kit), save it as `crates/dak-win/recursos/claude.svg` and build with `DAK_CARACTERISTICAS=icono-claude scripts/instalar.sh`. Check the trademark terms first; do not redistribute binaries that include it.

## Installer variables

`DAK_SRC_WIN` (Windows source folder, default `/mnt/c/dak-src`), `DAK_BIN` (where the WSL binaries go), `DAK_SIN_WIN=1` (skip the window and its requirements), `DAK_SOLO_SHELL=1` (shell integration only), `DAK_SIN_COMPILAR=1` (use already built binaries), `DAK_SIN_RELEVO=1` (do not hand over the running daemon), `DAK_SIN_COMPROBAR=1` (skip the requirements check), `DAK_CARACTERISTICAS` (cargo features for the window).

## Uninstall

```sh
dak desinstalar                                                        # removes the Claude Code settings file
pkill -x dakd; rm -f ~/.local/bin/dak ~/.local/bin/dakd ~/.local/bin/dak-statusline
sed -i '/^# dak: integración de shell/,+1d' ~/.zshrc ~/.bashrc
rm -f ~/.local/share/dak/dak.zsh ~/.local/share/dak/dak.bash
rm -rf ~/.config/dak ~/.local/state/dak
```

And delete the `%LOCALAPPDATA%\Dak` folder on Windows (and `C:\dak-src` and `C:\dak-target`, the source copy and the build). If `~/.zshrc` or `~/.bashrc` had a backup, it sits next to the original as `*.antes-de-dak`.

## More

- [Configuration](docs/configuracion.md) · [External sources](docs/fuentes-externas.md) · [Architecture](docs/arquitectura.md) · [Security](docs/seguridad.md) (all in Spanish)
- [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE) · [Third-party licenses](LICENSES-THIRD-PARTY.md)
- Español: [README.md](README.md)
