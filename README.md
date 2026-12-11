# AetherCast

**One studio. Every platform.**

AetherCast is an independent, native Rust streaming and audiovisual production project based on [Midulive](https://github.com/midudev/midulive). Its goal is hardware-accelerated live production on Windows and macOS, with Linux as a future target.

[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)
[![Development](https://img.shields.io/badge/status-in%20development-orange.svg)](https://github.com/LiliumFra/AetherCast/pull/1)

> **Development preview — not a downloadable Windows application.** The upstream macOS application is preserved in source form; AetherCast branding, native Windows backends and installation packages are not complete. No AetherCast performance claims or supported releases have been established.

## Platform status

| Platform | Current status |
| --- | --- |
| Windows 10/11 x64 | Native application port in development; portable protocol and native graphics tests passed on Windows Server; H.264-only MP4 round trip passed; integrated monitor/audio recording unverified |
| macOS 14+ (Apple Silicon) | Upstream source retained; 267 regression tests passed; one telemetry test corrected, retest pending |
| Linux | Initial portable protocol tests passed; desktop application planned |
| Windows ARM64 | Future target |

## Product direction

The inherited engine includes scene and source composition, multistream RTMP/RTMPS, independent horizontal and vertical canvases, MP4/FLV recording, adaptive bitrate, reconnecting destinations, Twitch and YouTube integration, chat, media and browser sources, camera background removal and OBS configuration import. These are inherited macOS features, not verified Windows features.

The Windows port aims to preserve this behavior using native capture, GPU compositing, hardware encoding and WASAPI audio. A complete application should not require Electron or OBS. Hardware compatibility and performance must be measured, not assumed.

## Development

```sh
git clone https://github.com/LiliumFra/AetherCast.git
cd AetherCast
git remote add upstream https://github.com/midudev/midulive.git
cargo test --locked -p aethercast-portable-core
```

The original macOS application can be built for development on macOS 14+ with stable Rust using `cargo run --release -p midulive`. The current binary still uses the upstream name; do not distribute it as AetherCast.

- [Windows port and verification backlog](docs/WINDOWS_PORT.md)
- [Developer guide](docs/DEVELOPMENT.md)
- [Inherited macOS user guide](docs/GUIDE.md)
- [Foundation integration (merged pull request)](https://github.com/LiliumFra/AetherCast/pull/1)
- [Continuous integration](https://github.com/LiliumFra/AetherCast/actions)

### Experimental Windows graphics diagnostic

```powershell
cargo test --locked -p aethercast-windows-platform
cargo run --locked -p aethercast-windows-platform --example gpu_probe
```

This diagnostic enumerates graphics adapters and probes Direct3D 11; it is not the streaming application. The graphics foundation passed CI; interactive monitor capture and the new audio backend remain experimental. The experimental monitor recorder now connects DXGI, CPU NV12 conversion and Media Foundation H.264/AAC. Compilation and physical testing of the integrated recorder remain pending.

```powershell
cargo run --locked -p aethercast-windows-platform --example record_desktop
```

Experimental software H.264/AAC elementary encoders and an audiovisual RTMP publisher are also present. Local synthetic and opt-in desktop stream diagnostics require a separately started local RTMP server. A reference scene compositor, PCM mixer, upsampler, bounded audiovisual queue, native window discovery and hardware MFT discovery are implemented; the synthetic diagnostic exercises the media pipeline. Experimental WGC window capture, D3D11 composition/NV12 conversion, explicit asynchronous hardware H.264 encoding, live WASAPI mixing and bounded RTMP reconnect are also present. Native camera/file NV12 sources and explicit hardware H.264 RTMP publishing are now implemented experimentally, including a selected-window diagnostic. No integrated streaming test has run yet. See the [port guide](docs/WINDOWS_PORT.md) for opt-in recording and streaming commands and limitations. GitHub Actions is manual-only during implementation; no release is enabled.

## Contributing

Keep changes small and tested. Preserve working macOS behavior, avoid duplicate implementations and isolate native FFI. Report the OS, hardware, driver version, reproduction steps and relevant logs; remove tokens, stream keys and personal information before sharing logs.

## License and acknowledgments

Based on Midulive by midudev (https://github.com/midudev/midulive).

AetherCast is distributed under [GPL-3.0-only](LICENSE), subject to the preserved [additional notices](NOTICE.md) and [trademark policy](TRADEMARKS.md). Third-party notices are in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). The project is independent and is not endorsed by midudev. Upstream names and icons are retained only where necessary for development history and must not be used to brand modified releases.

### Experimental Windows UI integration

On this integration branch, an independent GPUI studio preview and native text/image overlays are available in source. They have not been compiled or validated yet. The preview supports explicitly selected monitor recording with optional multi-endpoint WASAPI audio, 10/30/60-second presets, 24/30/60 fps, bitrate selection and Stop and save. Audio is off by default. To build and launch it on Windows:

```powershell
cargo run --locked -p aethercast-windows-platform --features studio-ui --example studio_ui
```

See [Windows port guide](docs/WINDOWS_PORT.md#phase-13-windows-ui-integration-branch-experimental). No complete Windows studio release is available.

### Experimental Windows integration

The separate `integration/elegant-windows` branch imports the complete Windows
development history. It retains both the experimental native platform crate and
AetherCast's existing portable core and Windows tools. It is not a release or a
claim of native compatibility testing. The inherited installer and updater are
disabled pending an AetherCast signing identity. Do not distribute the inherited
branding or bundled model from this branch until their release packaging and
provenance have been reviewed. GitHub Actions remain manual.
