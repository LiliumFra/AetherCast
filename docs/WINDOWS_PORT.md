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
