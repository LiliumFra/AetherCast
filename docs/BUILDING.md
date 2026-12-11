# Build and verify AetherCast

Use the same Git revision in every platform check. Record the target, OS
version, toolchain, GPU/driver and command alongside the result. A check does
not prove the app starts; a launch does not prove capture or encoding works.

## Portable suite from main

Install Rust with the stable toolchain. On Linux, provide a native C toolchain
(`cc`, make, and the tools required by any dependency build). On Windows prefer
the native MSVC toolchain; on macOS use Apple’s Command Line Tools.

```sh
cargo check --locked -p aethercast-portable-core --all-targets
cargo test --locked -p aethercast-portable-core --all-targets
cargo build --locked -p aethercast-portable-core --all-targets
cargo clippy --locked -p aethercast-portable-core --all-targets
```

Use `--offline` only once the locked dependencies are available locally. The
tests exercise media/protocol code and synthetic portal responses. They do not
open a camera, select a screen, or connect to streaming services.

## Native application checkpoints

| System | Where to inspect the code | Build gate | Runtime gate |
| --- | --- | --- | --- |
| Windows x64 | [Windows integration](https://github.com/LiliumFra/AetherCast/tree/integration/elegant-windows) | Native MSVC and Windows SDK; avoid interpreting a GNU cross-build as native acceptance | GPUI launch, WGC/DXGI, WASAPI, MP4 playback and local RTMP |
| Linux x86_64 | [Linux integration](https://github.com/LiliumFra/AetherCast/tree/integration/ngl-linux) | C/libclang toolchain and development files for PipeWire/SPA, ALSA/PulseAudio, WebKitGTK, V4L2, Vulkan and windowing as required by the donor | Wayland portal with consent and separate X11 run; capture, audio, MP4 and RTMP |
| macOS ARM64 | Existing native app in [main](https://github.com/LiliumFra/AetherCast/tree/main) | Native build with the Apple SDK; preserve the platform-specific media frameworks | App launch, screen/camera/mic, recording and prior regression suite |

An optional diagnostic for Windows GNU cross-builds: if GPUI reports
`NotAttempted("x86_64-w64-mingw32-windres")`, provide target Binutils rather than
dropping the Windows manifest. A resource-only compile can pass before the target
C compiler, dependencies or application link are available; this does not replace
native MSVC validation.

For the current Windows and Linux staging applications, the inherited Cargo
package is named `midulive`. From the checked-out branch on its native host,
start with `cargo check --locked -p midulive`. Run full builds and tests only
after checking the result. The name is an implementation detail, not a
distributable AetherCast binary. Windows ARM64 and Linux ARM64 are future
validation targets, not supported downloads.

For a non-capturing Linux check from `main`:

```sh
cargo run --locked -p aethercast-portable-core --example linux_session_probe
cargo run --locked -p aethercast-portable-core --example linux_screencast_probe
```

The first classifies the session. The second reads an already-running portal’s
capabilities; an absent portal does not mean PipeWire itself is broken, and a
successful probe does not grant permission to capture.

## Releases

GitHub Actions are manual. Do not publish installers until the application
passes the [integration gates](MULTIPLATFORM.md). No workflow or upstream
release scripts are part of these commands.
