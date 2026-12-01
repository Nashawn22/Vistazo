# Vistazo

Vista previa rápida de archivos en Windows 11: pon el puntero sobre un archivo del Explorador o del escritorio (o selecciónalo) y pulsa **Espacio**. Escrito en Rust.

*Quick file preview for Windows 11, written in Rust: press Space over a file in Explorer or on the desktop. The interface is in Spanish.*

## Qué muestra

| Tipo | Formatos |
|---|---|
| Imágenes | jpg, png, gif (sin animación), webp, bmp, tiff, ico; heic y avif si Windows tiene su códec |
| Video y audio | mp4, mkv, mov, webm, avi, wmv, mp3, m4a, flac, wav, ogg… con control de velocidad |
| PDF | con selección y copia de texto |
| Hojas | xlsx, xlsm, ods, csv, tsv: cuadrícula, pestañas y selección de rangos |
| Documentos | docx, odt, rtf, md, pptx, odp: texto, tablas e imágenes, con menú de secciones |
| Texto y código | txt, json, xml, py, js, cs… (hasta 512 KB) |
| Zip | contenido en árbol, sin extraer nada |
| Carpetas | cuadrícula; los archivos se abren en la misma ventana |

No muestra el contenido de `doc`, `xls` y `ppt` antiguos, de archivos con contraseña ni de los que están solo en la nube. Las hojas no enseñan gráficos, colores ni celdas combinadas, y muestran hasta 50.000 filas y 400 columnas. Las imágenes SVG y EMF dentro de documentos no se ven.

## Teclas

| Tecla | Qué hace |
|---|---|
| Espacio | Abre y cierra; dentro de una carpeta, abre lo que hay bajo el puntero |
| Esc, o un clic fuera | Cierra |
| Retroceso | Vuelve un nivel en las carpetas; reduce una ventana ampliada |
| Flechas | Siguiente o anterior archivo |
| Ctrl+A, Ctrl+C | Selecciona todo y copia |
| Ctrl+AvPág, Ctrl+RePág | Siguiente o anterior hoja o sección |

En un video a pantalla completa: Espacio pausa, ← y → saltan 5 segundos, Retroceso vuelve a la ventana y mantener pulsada la imagen reproduce a 2×.

## Cómo funciona

- Un solo programa de unos 1,3 MB, más dos librerías: [libmpv](https://mpv.io) para video y audio y [PDFium](https://pdfium.googlesource.com/pdfium) para PDF.
- Usa unos 2 MB de memoria en reposo. La ventana se dibuja con Direct2D sin usar la tarjeta gráfica; solo el video la usa.
- El teclado se escucha únicamente mientras el Explorador, el escritorio o la vista previa están activos, y Vistazo se aparta con programas a pantalla completa. No guarda ni envía nada.
- No se conecta a internet y no ejecuta macros ni fórmulas.

Las cifras de memoria y tamaño son de un solo equipo; pueden variar.

## Compilar

Requiere Windows 11 de 64 bits y [Rust](https://rustup.rs). Se ha compilado con `x86_64-pc-windows-gnu`, que no necesita Visual Studio.

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1 -Libraries
```

El resultado queda en `dist`. Abre `dist\vistazo.exe`; su icono aparece junto al reloj, con las opciones de pausar y salir.

`-Libraries` descarga [libmpv](https://github.com/shinchiro/mpv-winbuild-cmake) y [PDFium](https://github.com/bblanchon/pdfium-binaries) y comprueba que sean los esperados. Sin ellos, el video, el audio y los PDF muestran solo su ficha.

Para que los paneles usen otros iconos de carpeta, pon archivos PNG en `%LOCALAPPDATA%\Vistazo\iconos`: `carpeta`, `descargas`, `imagenes`, `documentos`, `musica`, `videos` y `escritorio`.

## Código

| Archivo | Qué contiene |
|---|---|
| `agent.rs`, `shell.rs` | Teclado, icono junto al reloj y qué archivo está bajo el puntero |
| `view.rs`, `ui.rs` | La ventana, sus modos y las piezas de dibujo |
| `simple.rs`, `docview.rs`, `tableview.rs`, `pdf.rs`, `media.rs` | Una vista para cada tipo de archivo |
| `tables.rs`, `numbers.rs`, `document.rs`, `markdown.rs`, `archive.rs` | Lectores de hojas, documentos y zip |
| `mpv.rs` | El reproductor |
| `tools/dump.rs` | Imprime lo que entienden los lectores: `cargo run --release --features dump -- --dump archivo` |

## Historia

La versión 1 estaba escrita en C# con WinUI 3 y sigue en el historial y en la descarga [v1.0.0](https://github.com/Nashawn22/Vistazo/releases/tag/v1.0.0). La versión 2 es una reescritura completa en Rust.

## Licencia y créditos

[GPL-3.0](LICENSE). Vistazo nació como parte de una versión modificada de [WinMac-Dock](https://github.com/Asteski/WinMac-Dock), de Asteski (GPL-3.0), y esta reescritura parte de aquel código. No es un producto oficial de WinMac-Dock.

Librerías de Rust: [windows](https://crates.io/crates/windows), [quick-xml](https://crates.io/crates/quick-xml), [roxmltree](https://crates.io/crates/roxmltree), [zip](https://crates.io/crates/zip) y [encoding_rs](https://crates.io/crates/encoding_rs). libmpv y PDFium tienen sus propias licencias.
