# Seguridad

Dak es versión temprana (0.1.0): no ha pasado ninguna auditoría externa. Esto es el modelo con el que está escrito y cómo avisarnos si lo rompes.

## Modelo

El supuesto es **un único usuario en su propia máquina**: todo lo que corre bajo tu usuario de WSL ya puede leer tus archivos, así que Dak no defiende de eso. Defiende de lo que **no** es tu usuario: una página web que intente hablar con tu máquina, otro usuario del equipo, un archivo malicioso en un proyecto, un texto raro que llegue por un hook o una orden externa.

- **Nada sale a la red.** Dak no tiene servidor, cuenta ni telemetría propia. El único tráfico de red es el de Claude Code con su servicio.
- **El HTTP local** (`127.0.0.1:47100`, solo el bucle local) **rechaza con 403** toda petición con cabecera `Origin` (los clientes legítimos —Claude Code, `dak`, `dak-statusline`— no la envían; un navegador sí) o con un `Host` que no sea `127.0.0.1`, `localhost` o `[::1]` con ese puerto (contra DNS rebinding). Con WSL en red «espejo», lo que escucha en `127.0.0.1` es alcanzable desde el navegador de Windows: por eso esas dos comprobaciones. Tiene un límite de conexiones, de tamaño de cuerpo (1 MB), de cabeceras y de tiempo por petición.
- **El socket de la ventana y el de control** son sockets Unix con permisos `0600` en `$XDG_RUNTIME_DIR/dak` (o `/run/user/<uid>`); solo tu usuario puede abrirlos. Solo acepta una ventana a la vez.
- **Todo texto que viene de fuera se sanea** antes de guardarse o mostrarse: sin caracteres de control, secuencias de escape ni caracteres bidireccionales (que pueden hacer que un texto se lea distinto de lo que es), y recortado. Cuenta para los hooks, la telemetría, las órdenes externas, los nombres de archivo y los títulos de conversaciones.
- **Resumen de herramientas con lista blanca.** Lo que Dak enseña de lo que hace Claude (`git status`, `cargo test`...) sale de una lista cerrada de órdenes y subcomandos: nunca argumentos, rutas, URLs ni valores (pueden llevar secretos). Tu pedido se guarda recortado y solo en memoria.
- **Lectura segura de archivos** (vista previa de imágenes y código): solo bajo tu carpeta personal, `/mnt/<letra>` o `/tmp`; la ruta se canonicaliza (los enlaces que salen de esas raíces y los `..` quedan fuera) y el archivo se abre sin seguir enlaces; nunca dentro de carpetas ocultas (`.ssh`, `.claude`, `.config`, `.git`...) ni archivos ocultos, `.env*`, `*.pem`, `*.key`, `.mcp.json` ni `settings*.json`; y el motivo de un rechazo es siempre el mismo. Topes: 8 MB por imagen, 256 KB por fragmento de texto. En `/mnt/c`, los nombres cortos de Windows (`NOMBRE~1`) se rechazan para que no esquiven esas reglas.
- **Ninguna orden pasa por un shell con datos externos.** Las órdenes externas de `config.toml` se ejecutan como lista de argumentos (sin shell), con límite de tiempo, y las sustituciones (`{slug}`, `{id}`...) van dentro del argumento. Abrir o retomar un proyecto usa `exec "$@"`; el `{id}` de retomar debe ser un uuid; la carpeta debe existir; y **abrir siempre pide confirmación en la ventana**.
- **Lo que Dak escribe es poco y acotado**: `config.toml` solo para añadir un proyecto (al final, sin tocar lo demás; si el archivo no es TOML válido, no escribe), el archivo de ajustes de `dak instalar` (solo si es suyo), su estado y su registro. La limpieza de disco solo ejecuta herramientas que conoce (`cargo clean`, vaciar cachés conocidas) con ids que la propia medición del demonio le dio, tras una confirmación, y no sigue enlaces ni cruza montajes.
- **Pocas piezas**: el servidor HTTP del demonio es propio (sin framework web) y las dependencias de Rust están fijadas con versión exacta en `Cargo.lock`.

## Lo que Dak no hace

- No cifra nada ni protege de otro proceso de tu mismo usuario.
- No valida lo que dice Claude Code: lo que llegue por `/hook` con el `Host` correcto y sin `Origin` se toma como verdadero (cualquier proceso local podría falsear sesiones).
- El ejecutable de Windows no está firmado.

## Cómo reportar un fallo de seguridad

Mira [SECURITY.md](../SECURITY.md): se reporta en privado con el aviso de seguridad del repositorio (**Security** →
**Report a vulnerability**), nunca en un issue público. Los fallos que no son de seguridad van a
[Issues](https://github.com/dakte-dev/dak/issues).
