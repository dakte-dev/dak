# Contribuir a Dak

Gracias por querer ayudar. Dak es una versión temprana mantenida por pocas personas: los cambios pequeños y bien probados entran rápido; los grandes, mejor hablarlos antes en un issue.

## Antes de empezar

- **Fallos y propuestas**: abre un [issue](https://github.com/dakte-dev/dak/issues) con lo que viste, lo que esperabas y tu versión de Windows y de WSL.
- **Fallos de seguridad**: no los abras en público; mira [docs/seguridad.md](docs/seguridad.md).
- La interfaz y los comentarios están en **español**; el código usa nombres en español. Escribe en español en lo que sea de producto; los mensajes de commit, al estilo `feat(dakd): …`, `fix(dak-win): …`, `test(dak): …`.

## Compilar y probar

```sh
cargo test --workspace      # en WSL o Linux: más de mil pruebas, no necesita Windows
scripts/win-build.sh check  # compila la ventana con el cargo.exe de Windows (hace falta Rust para Windows)
```

`cargo test --workspace` es lo que se pide en cada cambio. Si tocas la ventana, comprueba también que compila en Windows (`scripts/win-build.sh check`).

## Cómo trabajamos

- **Primero la prueba.** Escribe el test, comprueba que falla por la razón esperada y luego implementa lo mínimo. Un cambio lógico por commit.
- **Sin dependencias nuevas** salvo que haya una razón fuerte; las versiones están fijadas con `=`.
- **Los colores salen del tema** (`tema::p()`), nunca a mano.
- **Todo texto que llegue de fuera** (hooks, órdenes externas, nombres de archivo) se sanea y se recorta antes de guardarse o mostrarse.
- **Nada de datos reales** en el código, las pruebas ni los ejemplos (nombres de personas, clientes o proyectos, rutas de tu máquina, correos, tokens): usa nombres inventados (aurora, brisa, cobre…) y rutas como `/home/u`. No se aceptan aportaciones con datos reales. La comprobación automática del árbol público (`cargo test -p dak --test publicable`) **solo cubre correos ajenos** y los términos de la lista que le pases en `DAK_TERMINOS_NO_PERMITIDOS`: el resto lo revisa quien envía y quien revisa el cambio.
- **No añadas el logotipo de Claude** ni otro logotipo de terceros al repositorio.

## Licencia

Al contribuir aceptas que tu aportación se publica bajo la [licencia MIT](LICENSE) del proyecto.
