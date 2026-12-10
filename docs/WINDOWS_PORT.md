# Propuesta experimental: backend nativo de Windows para Midulive

Relacionado con [#1](https://github.com/midudev/midulive/issues/1). Esta rama propone componentes reutilizables para el port, no una aplicación Windows terminada. Conserva la interfaz, la marca, los recursos y el empaquetado originales de Midulive. El desarrollo experimental completo procede de [LiliumFra/AetherCast](https://github.com/LiliumFra/AetherCast); se ha adaptado el namespace de los crates para esta propuesta.

## Alcance

| Componente | Implementación |
| --- | --- |
| Núcleo portátil | Reutiliza los módulos originales de RTMP, FLV e internacionalización; reloj y utilidades multimedia compartidas |
| Captura | DXGI Desktop Duplication, Windows Graphics Capture y enumeración de ventanas |
| GPU | Direct3D 11, composición de capas del mismo dispositivo, conversión BGRA/NV12 por video processor y ruta de referencia CPU |
| Audio | WASAPI micrófono/loopback, QPC, mezcla multifuente, remuestreo lineal de referencia |
| Codificación | Media Foundation H.264 software y MFT hardware asíncrono, superficies DXGI, AAC-LC |
| Grabación | MP4 H.264/AAC; diagnóstico de monitor y audio |
| Streaming | Cliente RTMP/RTMPS original, empaquetado AVC/FLV, cola acotada y recuperación de sesión |
| Fuentes | Enumeración de cámaras y lector de vídeo de archivos a NV12 mediante Source Reader |

La aplicación principal continúa dependiendo de macOS. El nuevo crate `crates/windows-platform` es independiente y usa `windows-rs = 0.62.2`. La lógica de referencia está en `crates/portable-core` mediante módulos de fuente compartida. No se introduce FFmpeg, Electron o un servicio externo. La nueva implementación no cambia las credenciales OAuth ni el workflow de publicación original.

## Validación

En revisiones anteriores del fork se ejecutaron pruebas del núcleo portable en Windows, macOS y Linux y pruebas nativas básicas en Windows Server, incluida la codificación y decodificación de un MP4 H.264 de 30 fotogramas. Véanse los [resultados históricos](https://github.com/LiliumFra/AetherCast/actions/runs/48466142142). La suite macOS de esa revisión registró 267 aprobadas, una fallida por telemetría GPU ausente y nueve ignoradas; se corrigió posteriormente el test, aún sin reejecutar. Los cambios posteriores, esta adaptación de nombres y la integración actual NO están compilados ni certificados.

La CI añadida es manual exclusivamente. Comandos propuestos para validación local desde Windows:

```powershell
cargo test --locked -p midulive-portable-core
cargo test --locked -p midulive-windows-platform
cargo build --locked -p midulive-windows-platform --examples
cargo run --locked -p midulive-windows-platform --example capabilities
cargo run --locked -p midulive-windows-platform --example media_source
cargo run --locked -p midulive-windows-platform --example native_video
```

Los diagnósticos de captura requieren selección explícita de dispositivos o ventanas. Los de streaming requieren un servidor RTMP local iniciado aparte y no envían datos a destinos externos. El diagnóstico de grabación requiere un archivo de salida explícito.

## Bloqueantes antes de integrar o distribuir

- Recompilar y corregir los bindings nativos; ejecutar pruebas Windows, Linux y macOS.
- Validar captura real, audio, decodificación, composición, reproducción RTMP y recuperación con dispositivos físicos, GPU y controladores representativos.
- Integrar las fuentes y el backend con el motor, la configuración y GPUI del proyecto principal; la interfaz Windows aún no existe.
- Implementar WebView2, texto, segmentación, fuentes de audio de archivos, gestión de escenas y multistream completo.
- Validar sincronización, formatos de color, codificadores hardware, latencia, consumo y manejo de errores. No se han medido rendimiento ni zero-copy extremo a extremo.
- Completar HEVC/AV1, compatibilidad de distribución Windows, revisión de seguridad/licencias y empaquetado independiente antes de publicar binarios.

Esta propuesta puede dividirse por subsistema para revisión. No se pide fusionarla como soporte Windows terminado. Los módulos experimentales pueden servir de referencia para otros ports que ya están en discusión en el issue #1.

## Referencias

- [DXGI Desktop Duplication](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api)
- [Windows Graphics Capture](https://learn.microsoft.com/en-us/windows/uwp/audio-video-camera/screen-capture)
- [Media Foundation](https://learn.microsoft.com/en-us/windows/win32/medfound/microsoft-media-foundation-sdk)
- [Asynchronous MFTs](https://learn.microsoft.com/en-us/windows/win32/medfound/asynchronous-mfts)
- [WASAPI](https://learn.microsoft.com/en-us/windows/win32/coreaudio/wasapi)

## Revisión de los ports comunitarios y reproducción temporizada (2026-12-10)

Se inspeccionó el código de [jonathanmanchego/midulive, windows-port](https://github.com/jonathanmanchego/midulive/tree/windows-port), revisión [c2d4ad9](https://github.com/jonathanmanchego/midulive/commit/c2d4ad9bbf133b62d1d7cf4514d1055cde09fbef), incluyendo Cargo.toml, main, engine/mod, platform/lib, WGC y la documentación. Su autor informa pruebas en Windows 11; no se reprodujeron aquí. El otro [port fase 0](https://github.com/rodrigobustamante/midulive/tree/chore/windows-phase-0) fue identificado por la discusión del issue; no se ha auditado su código completo.

| Aspecto | Este backend | Port windows-port |
| --- | --- | --- |
| Integración | Crates y diagnósticos independientes | Alternativas cfg del motor y API de plataforma compartida |
| Composición | Video processor experimental | Capa gráfica compartida con compositor y preview |
| UI | Pendiente | GPUI y adaptaciones Windows presentes |
| Fuentes | Monitor, ventana, cámara y archivo sin editor | WebView2, DirectWrite, segmentación, cámara y archivo integrados según código/documentación |
| Validación | Pruebas históricas parciales; revisión actual no compilada | Pruebas Windows reportadas por autor; regresión macOS pendiente de confirmación |

No se ha importado el port ajeno ni se atribuyen sus funcionalidades a este trabajo. La integración futura debe preservar procedencia, licencia GPL-3.0 y avisos, y evitar activar sus workflows o distribuir binarios con la marca original.

Cambios propios: `playback_clock.rs` proyecta PTS de origen en una rejilla constante de salida usando aritmética entera de 128 bits. `stream_file.rs` usa el lector nativo, selecciona el fotograma disponible más reciente por tick, repite fotogramas entre PTS, y transmite vídeo sin audio a localhost únicamente. Requiere dimensiones constantes y metadatos explícitos de matriz BT.709 y rango limitado; no garantiza gestión completa de HDR ni conversión de color. El comando admite un archivo local y una duración máxima de 1–60 segundos. No implementa seek, bucle o audio de archivo. El reloj tiene una prueba para PTS negativos, límites fraccionales, regresión temporal y sesiones largas.

```powershell
cargo run --locked -p midulive-windows-platform --example stream_file -- input.mp4 10 1935
```

También se corrigieron los campos de color ausentes en VideoFormat, se excluyó el proceso propio del listado de ventanas y se limitó la copia WGC a ContentSize para no copiar píxeles indefinidos del pool. Referencia: [Microsoft WGC](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture), [windows-rs 0.62.2 CopySubresourceRegion](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/Direct3D11/struct.ID3D11DeviceContext.html). Los cambios están pendientes de compilación y pruebas; Actions sigue manual.
