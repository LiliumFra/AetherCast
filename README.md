# AetherCast

![AetherCast — One studio. Every platform.](resources/brand/aethercast-banner.svg)

AetherCast is a native studio for live streaming and recording, built primarily
in Rust. The goal is one application for **Windows, Linux, and macOS**, with
one codebase, shared scenes and mixing, and native media backends for each OS.

**Development preview.** The common core is in `main`. The complete desktop
application is not yet validated across all three systems, and there are no
recommended end-user installers.

[Build and test](docs/BUILDING.md) · [Platform integration](docs/MULTIPLATFORM.md) ·
[Brand assets](docs/BRAND.md) · [Project site source](web/) · [License](LICENSE)

## Platform status

| Platform | In development | Not yet established |
| --- | --- | --- |
| Windows 10/11 x64 | Native capture, composition and encoding in [Windows integration](https://github.com/LiliumFra/AetherCast/tree/integration/elegant-windows) | End-to-end validation of the integrated desktop app |
| Linux (Wayland and X11) | Portal checks in `main`; native capture, audio and rendering in [Linux integration](https://github.com/LiliumFra/AetherCast/tree/integration/ngl-linux) | Native build and interactive capture-to-output verification on both session types |
| macOS 14+ (Apple Silicon) | Native upstream application and Apple media frameworks retained | Regression run against the eventual unified app |

The Windows and Linux branches are temporary integration work, not separate
products. The target is to build the complete application for all three systems
from the same revision of `main`.

## What the studio is meant to do

- Build scenes with screen, window, camera, audio and media sources.
- Record locally and publish to RTMP/RTMPS destinations from the same project.
- Manage horizontal and vertical output, levels and quality in one native interface.
- Use hardware acceleration where supported and report when a fallback is in use.

The [integration guide](docs/MULTIPLATFORM.md) distinguishes inherited code,
validated components and work still pending. See also the
[inherited macOS guide](docs/GUIDE.md) and the [Windows preview notes](docs/WINDOWS_PORT.md).

## Start with the portable core

```sh
git clone https://github.com/LiliumFra/AetherCast.git
cd AetherCast
cargo test --locked -p aethercast-portable-core --all-targets
```

This runs portable media, protocol and portal tests, not a full studio build.
[Build instructions](docs/BUILDING.md) explain the native checks separately.
GitHub Actions remain manual; a successful build alone does not make a release.

## License and attribution

Based on Midulive by midudev (https://github.com/midudev/midulive).

AetherCast is independent and is not endorsed by midudev. The source is
[GPL-3.0-only](LICENSE), with [additional notices](NOTICE.md),
[trademark terms](TRADEMARKS.md), and [third-party licenses](THIRD_PARTY_LICENSES.md).
Donor branches and commit history are recorded in the
[platform integration guide](docs/MULTIPLATFORM.md).
