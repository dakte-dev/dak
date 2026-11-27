# Fuentes externas (opcional)

Dak funciona solo con tus [`[[proyecto]]`](configuracion.md). Si además usas un gestor de tareas propio, puedes conectarlo con **órdenes que imprimen JSON**; Dak las ejecuta cada pocos segundos (sin shell, con un límite de 5 s) y enseña lo que cuenten:

| Configuración | Qué da a Dak | Qué aparece en la ventana |
|---|---|---|
| `espacios.listar` | los proyectos y, por cada uno, lo que te espera, avisos y su último cierre | la barra de proyectos (si no hay `[[proyecto]]`), «Ver lo que te espera», avisos y proyectos de «te espera» |
| `espacios.abrir` | cómo abrir un proyecto de esa lista | abrir y retomar desde la barra |
| `pedidos.listar` | pedidos abiertos de un proyecto a otro | líneas «pedido de…» bajo cada proyecto y el total en la barra de estado |
| `pedidos.crear` y `pedidos.nota` | crear una tarjeta | «Pedir revisión» en «Qué pesa en…» (espacio en disco) |

Si una orden falla, tarda o devuelve algo que no entiende, Dak conserva lo último que le valió y lo dice en la barra de estado (`espacios: error`, `pedidos: formato cambiado`...). Ninguna es necesaria: sin ellas, simplemente no se ve esa parte.

Cada texto que llega se **sanea**: se quitan caracteres de control y caracteres bidireccionales, y se recorta (nombres a 96 caracteres, rutas a 256, avisos a 256, títulos a 80). Hasta 32 proyectos, 20 repos y 20 avisos por proyecto.

## `espacios.listar`

```toml
[espacios]
listar = ["mi-gestor", "resumen"]
```

La orden imprime un objeto JSON con `version: 1`. Cualquier otra versión se rechaza.

```json
{
  "version": 1,
  "proyectos": [
    {
      "slug": "aurora",
      "nombre": "Aurora",
      "workspace": "/home/u/aurora",
      "repos": ["/home/u/aurora/web", "/home/u/aurora/api"],
      "esperando": [
        { "id": "T-12", "titulo": "Aprobar el presupuesto", "dias_sin_cambio": 2 },
        { "id": "T-15", "titulo": "Revisar el borrador", "dias_sin_cambio": 9 }
      ],
      "ultimo_cierre": "2026-11-20",
      "avisos": [
        { "texto": "Caduca el dominio", "nivel": "urgente", "fecha": "2026-11-23" },
        { "texto": "Hay una versión nueva", "nivel": "info", "fecha": null }
      ]
    },
    { "slug": "brisa", "nombre": "Brisa" }
  ]
}
```

| Campo | Tipo | Notas |
|---|---|---|
| `proyectos[].slug` | texto | **Obligatorio.** Identificador estable; es lo que reciben `espacios.abrir` y `dak <proyecto>`. |
| `nombre` | texto | Lo que se ve. Por defecto, el `slug`. |
| `workspace` | texto o `null` | Carpeta del proyecto (ruta de WSL). Sin ella no hay «Abrir carpeta», ni medida de disco, ni reparto de sesiones por carpeta. |
| `repos` | lista de textos | Otras carpetas que cuentan como del proyecto (una sesión abierta en ellas se asigna al proyecto). |
| `esperando` | lista de tarjetas | Lo que le espera al usuario. Dak muestra cuántas hay y los días de la más antigua. Cada tarjeta: `id` (texto), `titulo` (texto), `dias_sin_cambio` (número). Todo opcional. |
| `ultimo_cierre` | texto o `null` | Fecha `AAAA-MM-DD` (lo demás se ignora) de la última vez que se cerró el trabajo del proyecto; la ventana enseña «cierre ayer», «cierre 19 nov»... |
| `avisos` | lista | `texto`, `nivel` (`info`, `atencion` o `urgente`; otro valor es `info`) y `fecha` (opcional). |

Los campos que no se conocen se ignoran (puedes añadir los tuyos). Las sesiones de Claude Code se asignan a un proyecto cuando su carpeta es el `workspace` o está dentro de él (o de un `repos`).

Con esta fuente configurada y sin `[[proyecto]]`, la ventana ofrece «Ver lo que te espera» (la misma orden, para un proyecto, cuando abres el menú).

### `espacios.abrir`

```toml
abrir = ["mi-gestor", "abrir", "{slug}"]
```

Se ejecuta con tu shell de login dentro de un panel de la ventana (`$SHELL -lic "mi-gestor abrir aurora"`; el `{slug}` se sustituye y se entrecomilla), en el `workspace` del proyecto. Abrir pide confirmación en la ventana.

Para **retomar** una conversación, Dak vuelve a ejecutar esa orden añadiendo `--dry-run` (que debe imprimir **una sola línea**: la orden que lanzaría, con ` claude ` dentro, sin `--continue` ni `--resume` y sin encadenar otros comandos) y le añade `--resume <uuid>`. Si tu orden no sabe imprimir eso, Retomar no se ofrece; abrir sigue funcionando.

## `pedidos.listar`

```toml
[pedidos]
listar = ["mi-gestor", "pedidos", "--json"]
```

```json
{
  "version": 1,
  "tarjetas": [
    { "id": "T-30", "proyecto": "aurora", "titulo": "Preparar el contrato", "estado": "pendiente", "dias_sin_cambio": 3, "pedido_por": "brisa" },
    { "id": "T-31", "proyecto": "aurora", "titulo": "Revisar el diseño", "estado": "esperando", "dias_sin_cambio": 1, "pedido_por": "delta" },
    { "id": "T-32", "proyecto": "aurora", "titulo": "Ya hecha", "estado": "hecho", "dias_sin_cambio": 5, "pedido_por": "brisa" }
  ]
}
```

Una **tarjeta** es un pedido de `pedido_por` (el `slug` del proyecto que pide) a `proyecto` (el `slug` del que recibe).

| Campo | Notas |
|---|---|
| `id` | Identificador de la tarjeta. |
| `proyecto` | `slug` del proyecto destino. Si no es uno conocido, el pedido se anota en el registro y no se muestra. |
| `titulo` | Lo que se pide. |
| `estado` | Solo cuentan `pendiente` y `esperando`; `hecho`, `descartada`... se ignoran. |
| `dias_sin_cambio` | Número o `null`. Las más recientes salen primero; sin dato, al final. |
| `pedido_por` | `slug` del proyecto que pide. Una tarjeta sin él, o de un proyecto a sí mismo, no es un pedido. |

Una tarjeta mal formada se salta sin tirar las demás. Se guardan como mucho 5000 pedidos abiertos y la ventana enseña los más recientes de cada proyecto (el total sale en la barra de estado).

## `pedidos.crear` y `pedidos.nota`

Para el botón **Pedir revisión** que sale en «Qué pesa en…» (el panel de espacio en disco): Dak mide las carpetas más pesadas del proyecto, pide confirmación en la ventana y crea una tarjeta con título fijo («Revisar qué archivos grandes se pueden borrar (…)») en *tu* gestor. **Dak no borra nada**: decides tú.

```toml
[pedidos]
crear = ["mi-gestor", "add", "{slug}", "{titulo}"]
nota = ["mi-gestor", "nota", "{slug}", "{id}", "{nota}"]
```

- `crear` recibe `{slug}` (proyecto) y `{titulo}`, y debe imprimir el **id de la tarjeta** como primera palabra de su salida.
- `nota` (opcional) recibe además `{id}` y `{nota}` (la lista de rutas y tamaños; los nombres de archivo van entre «…» y tras una frase fija que avisa de que no son instrucciones). Si falla, la tarjeta ya existe y Dak lo dice.
- Cada argumento es literal y los marcadores se sustituyen **dentro** del argumento donde estén; no hay shell.

Sin `pedidos.crear`, el botón no aparece.

## Conectar un gestor sencillo

Cualquier cosa que imprima ese JSON vale. Un ejemplo mínimo, un script que lee un archivo tuyo:

```sh
#!/bin/sh
# ~/bin/mis-espacios: lista tus proyectos desde un JSON que mantienes tú
cat ~/.config/mis-espacios.json
```

```toml
[espacios]
listar = ["/home/tu-usuario/bin/mis-espacios"]
abrir = ["/home/tu-usuario/bin/abrir-espacio", "{slug}"]
```
