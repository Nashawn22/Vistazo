# Vistazo

Vista previa rápida de archivos en Windows 11: pon el puntero sobre un archivo del Explorador o del escritorio (o selecciónalo) y pulsa **Espacio**.

*Quick file preview for Windows 11: press Space over a file in Explorer or on the desktop. The interface is in Spanish.*

## Qué muestra

| Tipo | Formatos |
|---|---|
| Imágenes | jpg, png, gif, webp, bmp, tiff, ico; heic y avif si Windows tiene su códec |
| Video y audio | mp4, mkv, mov, webm, avi, wmv, mp3, m4a, flac, wav, ogg… |
| PDF | con selección y copia de texto |
| Hojas | xlsx, xlsm, ods, csv, tsv: cuadrícula, pestañas, selección de rangos |
| Documentos | docx, odt, rtf, md, pptx, odp (texto, tablas e imágenes) |
| Texto y código | txt, json, xml, py, js, cs… |
| Zip | contenido en árbol, sin extraer nada |
| Carpetas | cuadrícula; los archivos se abren en la misma ventana |

No muestra el contenido de `doc`, `xls` y `ppt` antiguos ni de archivos con contraseña. Las hojas no enseñan gráficos, colores ni celdas combinadas.

## Teclas

| Tecla | Qué hace |
|---|---|
| Espacio | Abre y cierra; dentro de una carpeta, abre lo que hay bajo el puntero |
| Esc | Vuelve un paso o cierra |
| Flechas | Siguiente archivo |
| Ctrl+A, Ctrl+C | Selecciona todo y copia |
| Retroceso | Devuelve a su tamaño una ventana ampliada |

En un video a pantalla completa: Espacio pausa, ← y → saltan 5 segundos, Esc cierra y mantener pulsada la imagen reproduce a 2×.

## Cómo funciona

- `Vistazo.exe`: agente pequeño. Solo escucha el teclado mientras el Explorador, el escritorio o la vista previa están activos, y se aparta con programas a pantalla completa. No guarda ni envía nada.
- `VistazoViewer.exe`: la ventana (WinUI 3). Se abre cuando hace falta y se cierra tras 15 minutos sin uso.

No se conecta a internet, no ejecuta macros ni fórmulas y no descarga archivos que estén solo en la nube.

## Compilar

Requiere Windows 11 de 64 bits y el [SDK de .NET 10](https://dotnet.microsoft.com/download).

```powershell
powershell -ExecutionPolicy Bypass -File build.ps1 -Libraries
```

El resultado queda en `dist`. Abre `dist\Vistazo.exe`; su icono aparece junto al reloj, con las opciones de pausar y salir.

`-Libraries` descarga [libmpv](https://github.com/shinchiro/mpv-winbuild-cmake) (video y audio) y [PDFium](https://github.com/bblanchon/pdfium-binaries) (PDF) y comprueba que sean los esperados. Sin ellos, esos tipos muestran solo su ficha. Cada librería tiene su propia licencia.

Los errores se anotan en `%LOCALAPPDATA%\Vistazo\Vistazo.log`. Ahí pueden aparecer rutas de archivos que fallaron al abrirse.

## Licencia y créditos

[GPL-3.0](LICENSE). Vistazo nació como parte de una versión modificada de [WinMac-Dock](https://github.com/Asteski/WinMac-Dock), de Asteski (GPL-3.0). De ese proyecto se adaptaron la lectura de iconos, el listado de carpetas y otras piezas de apoyo, en noviembre de 2026. No es un producto oficial de WinMac-Dock.
