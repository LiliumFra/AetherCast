# Development

Requires stable Rust. macOS 14 or later is the complete platform; Linux is an in-progress port with Vulkan compositing and a CPU fallback pipeline.

Linux build dependencies (Debian/Ubuntu names): `libpipewire-0.3-dev`, `libspa-0.2-dev`, `libpulse-dev`, `libv4l-dev`, `libwebkit2gtk-4.1-dev`, `libclang-dev`, `pkg-config`, plus the usual Wayland/X11 development packages required by GPUI. Wayland screen capture needs a running PipeWire session, `xdg-desktop-portal`, a desktop portal backend and a session manager such as `wireplumber`; X11 uses direct `GetImage` capture as a CPU fallback and does not need the portal; it embeds the cursor through XFixes when available. The CPU fallback works without special GPU support; Vulkan compositing needs a working Vulkan driver (llvmpipe/lavapipe is enough for correctness tests), and capture-side zero-copy will additionally require DMA-BUF import. Hardware encoding uses Vulkan Video when available, with NVENC/OpenH264 fallbacks.

```sh
cargo run --release          # run
cargo test                   # tests, including UI tests in a headless window (run them in debug)
./scripts/bundle.sh          # build dist/Midulive.app, sign it and install it in /Applications
./scripts/package-linux.sh     # build dist/Midulive-X.Y.Z-linux-amd64.deb (Linux)
./scripts/make-icon.py       # regenerate the pixel-art icon (resources/AppIcon.icns)
./scripts/licenses.sh        # regenerate THIRD_PARTY_LICENSES.md after changing dependencies
./scripts/release.sh 0.2.0   # publish a release (see below)
```

`bundle.sh` signs with the first code-signing identity in your keychain (or `MIDULIVE_SIGN_IDENTITY`), so macOS keeps camera, mic and screen permissions between builds. If Midulive is open, the new build is installed as soon as you quit it.


## Linux port status

The Linux port keeps the same engine API and confines FFI/unsafe code to `crates/platform`:

- Implemented: V4L2 cameras (NV12/YUYV/MJPEG), PulseAudio/PipeWire-compatible microphone and monitor-source capture through CPAL, xdg-desktop-portal + raw PipeWire capture on Wayland, direct X11 display/window capture, Vulkan compositing (colored/textured/NV12 source quads, scaling, alpha blending, masks/borders/shadows and NV12 conversion) with CPU fallback, Vulkan Video H.264/HEVC hardware encoding when the driver supports it, NVIDIA NVENC H.264/HEVC as fallback, OpenH264 H.264 fallback and SoundKit AAC. Browser sources use hidden/offscreen WebKitGTK snapshots, media-file playback decodes through external `ffmpeg`/`ffprobe` processes to NV12 video plus 48 kHz PCM audio (the app does not link libavcodec), and camera/video background removal uses an embedded Apache-2.0 MediaPipe Selfie Segmenter ONNX model executed with tract. When Vulkan Video is available, Program compositing stays in GPU memory and the encoder consumes it without CPU readback; `--selftest` exercises composite → encode → record without UI.
- PipeWire advertises single-plane packed BGRA/RGBA DMA-BUF capture with the linear DRM modifier when the shared wgpu/Vulkan device exposes `VULKAN_EXTERNAL_MEMORY_DMA_BUF`; those frames are imported directly as Vulkan textures for the compositor. The NVIDIA Tesla T4 used for validation does not expose that extension, so this path is compile-checked but not hardware-validated there, and non-linear/multi-planar modifiers still fall back to CPU. PipeWire MemFd/SHM and X11 `GetImage` otherwise copy through CPU memory, with the packed-BGRA conversions using one-pass integer BT.601 and aligned NV12 planes to avoid additional upload repacking. Once composited, the Program output can remain in GPU memory and feed the Vulkan Video encoder without CPU copies; preview rendering still performs a GPU→CPU readback plus the final image copy, but Vulkan/CPU previews now stay BGRA instead of doing an NV12 conversion followed by floating-point YUV→RGB conversion. NVENC remains as an NVIDIA fallback and receives CPU memory. X11 capture embeds the cursor through XFixes in standard true-color BGR visuals. CPU capture is slow on large desktops in debug builds. The vendored `gpu-video` crate carries a small NVIDIA-specific workaround because driver 580 segfaults while querying Vulkan Video encode quality levels (see `vendor/gpu-video/MIDULIVE.md`).
- OpenH264 is a development fallback, not the licensing decision for a production codec. OpenH264 itself is BSD-licensed, but Cisco's patent-license promise applies to Cisco's prebuilt binaries; a self-compiled distributed binary needs separate legal review. Releases should prefer hardware encoding (currently Vulkan Video when the driver supports it or NVENC on NVIDIA) or load Cisco's official binary explicitly. Do not treat the current fallback as confirmation that patent obligations are covered.
- Portal capture requests a persistent restore token and stores it with user-only permissions in `~/.config/midulive/portal-restore-token` (set `MIDULIVE_PORTAL_PERSIST=0` to disable this); whether reusing the token avoids the chooser depends on the portal backend. Browser/media capture remains CPU-copy based: WebKitGTK snapshots are copied into BGRA frames, although unchanged snapshots are not republished, and FFmpeg decodes media into NV12/PCM pipes with inactive decode processes suspended. Linux preview painting works through a CPU image copy rather than a shared GPU texture. Rounded/circular masks, borders, shadows and person cutout are implemented in both the Vulkan and CPU compositors; segmentation inference runs on CPU with tract and its fast mode processes at most alternate capture generations. On Wayland the portal may ask the user to choose the screen/window when capture starts; `--selftest --display --secs 2` is the smoke test for both Wayland and X11 capture.
- Known rendering risk: in an Ubuntu 22.04 headless VM, GPUI on X11 selected llvmpipe/Vulkan and the window stayed transparent even though Wayland+Vulkan and X11+GL rendered correctly. The same X11/headless setup renders and interacts correctly when GPUI/wgpu selects the NVIDIA Tesla T4 Vulkan driver, so this now looks like an llvmpipe presentation compatibility issue rather than a general X11+Vulkan failure.

## Platform credentials

Twitch and YouTube sign-in need OAuth apps of your own. They are not in the code, so a fork can't present itself as this app. Put them in `.env.local` (ignored by git); `build.rs` embeds them at compile time:

```sh
MIDULIVE_TWITCH_CLIENT_ID=...
MIDULIVE_YOUTUBE_CLIENT_ID=...
MIDULIVE_YOUTUBE_CLIENT_SECRET=...
```

Environment variables with the same names work too, at build time or at run time. If you create `.env.local` after a build, `touch build.rs`.

- **Twitch**: register an app at [dev.twitch.tv/console/apps](https://dev.twitch.tv/console/apps) with client type **Public** (`http://localhost` works as redirect URL). Sign-in uses the OAuth device code flow.
- **YouTube**: create an OAuth client of type **Desktop app** in [Google Cloud Console](https://console.cloud.google.com/apis/credentials), enable **YouTube Data API v3** and add your account as a test user. The secret of a desktop client is not confidential. It can also be set in **Settings → Stream**. The live chat is polled (5 quota units per request, 10,000 a day by default): every 4 s while busy, up to 12 s when quiet.

## Releases

```sh
./scripts/release.sh 0.2.0       # set the version, commit "chore(release): v0.2.0" and push
./scripts/release.sh --dry-run   # only build and zip the current version in dist/
```

The release commit triggers [`.github/workflows/release.yml`](../.github/workflows/release.yml), which builds and validates the app on macOS and Linux runners, tags `vX.Y.Z` and publishes the GitHub release with `Midulive-X.Y.Z-macos-arm64.zip`, `Midulive-X.Y.Z-linux-amd64.deb`, their SHA-256 files and notes grouped from the conventional commits since the previous tag. The Linux job runs the software selftest before packaging; `scripts/package-linux.sh` derives linked-library dependencies with `dpkg-shlibdeps` and keeps dynamically loaded Vulkan/X11/Wayland/PulseAudio backends explicit. The Action needs the `MIDULIVE_TWITCH_CLIENT_ID` repository secret (and, optionally, `MIDULIVE_YOUTUBE_CLIENT_ID` / `MIDULIVE_YOUTUBE_CLIENT_SECRET`).

Builds from the Action are ad-hoc signed and not notarized; the release notes explain how to open them. Locally, `scripts/package.sh` (behind `--dry-run`) signs with the hardened runtime, notarizes and staples when there is a **Developer ID Application** certificate in the keychain and a notarytool profile in `MIDULIVE_NOTARY_PROFILE` (`xcrun notarytool store-credentials`).

## Website

[`web/`](../web) is the site at [midu.live](https://midu.live): plain HTML, CSS and JS, served by a static-assets Cloudflare Worker ([`web/wrangler.jsonc`](../web/wrangler.jsonc)). Cloudflare's Git integration (Workers Builds) publishes it on every push to `main` that touches `web/`. Preview it with any static server and publish it by hand with:

```sh
cd web && npx wrangler deploy   # set CLOUDFLARE_ACCOUNT_ID if your login has several accounts
```

## Diagnostics

The app logs to `~/Library/Logs/Midulive/midulive.log` on macOS and `~/.local/state/midulive/midulive.log` on Linux (`MIDULIVE_LOG_DIR` to change it): streams starting and stopping, every destination's connections and reconnections, adaptive bitrate changes, devices and captures that reopen, and the exact thread and location of a crash. `MIDULIVE_CONFIG_DIR` uses an alternative settings folder.

`MIDULIVE_FAULTS` simulates failures to rehearse recovery (seconds after each capture starts; each happens once): `screen-stop`, `camera-stall`, `mic-stall`.

```sh
open -n -a /Applications/Midulive.app --env MIDULIVE_FAULTS=screen-stop=15,camera-stall=20,mic-stall=25
```

End-to-end test without the UI (composites, encodes, records and streams):

```sh
cargo run -- --selftest --secs 5 rtmp://127.0.0.1:1935/live
cargo run -- --selftest --list    # detected displays, windows, cameras and microphones
MIDULIVE_FRAME_TIMINGS=1 cargo run --release -- --selftest --1080p60 --secs 10   # per-frame timings
./scripts/benchmark-linux.py --mode 1080p60 --secs 8                              # reproducible summary
./scripts/benchmark-linux.py --mode 1080p30 --secs 8 --display                    # with real X11/portal capture
```

Linux performance reference: on the same machine, compare steady-state frames after startup. A usable reference result should sustain the selected frame rate with no steady-state negative frame margins; at 1080p60 the frame budget is 16.7 ms. The benchmark reports fps, process CPU, average/p95 total and encoder-submit timings, negative margins and ffprobe packet/frame-rate validation. GPU/driver combinations differ, so treat the numbers as a regression reference rather than a cross-machine guarantee.

Measured on this VM (Tesla T4 driver 580.196.07, 8-core Xeon Platinum 8259CL, release build, HEVC through Vulkan Video with compositor→encoder zero-copy; process CPU 100% means one core):

| Workload | fps | CPU | total avg/p95 | encoder submit avg/p95 | steady margins | MP4 validation |
|---|---:|---:|---:|---:|---|---|
| Synthetic 1080p60 | 60.14 | 11.9% | 0.65/0.64 ms | 0.58/0.63 ms | minimum +2.82 ms, 0 negative | HEVC 1920×1080, 480 frames in 7.999 s |
| Real X11 capture 1080p30 | 29.97 | 97.6% | 6.37/15.40 ms | 0.49/0.69 ms | minimum +17.09 ms, 0 negative | HEVC 1920×1080, 240 frames in 8.000 s |

The X11 capture figure includes the direct CPU `GetImage` capture of a 2048×1536 root display. Before the integer/aligned copy optimizations and asynchronous encoder, the same X11 reference used 120.3% CPU with 21.01/43.98 ms total avg/p95 and negative steady-state margins; the remaining CPU cost is capture-side, not Vulkan Video submission.

Selftest options: `--hevc`, `--software`, `--flv`, `--camera`, `--mic`, `--display`, `--window <id>`, `--video <path>`, `--browser <url>`, `--effects`, `--remove-bg`, `--vertical`, `--late-vertical`, `--preview-vertical`, `--transition`, `--snapshot <file.png>`.

Long-running tests:

```sh
cargo test --locked day_long_recording -- --ignored                        # 26 h of accelerated recording index
cargo test --locked repeated_publications_release_native_sessions -- --ignored   # 50 stream/record start-stops
cargo test --release ui_frame_costs -- --ignored --nocapture               # CPU per window repaint
```

## How it stays light

- On macOS, capture, compositing, preview and encoding share the same IOSurface buffers: video never goes through the CPU. The Metal compositor writes NV12, the format the encoder takes. On Linux, Vulkan compositing and Vulkan Video encoding now share the same wgpu device and the Program output stays in GPU memory; capture-side DMA-BUF import is conditional on driver support (single-plane packed linear buffers only for now).
- An unchanged scene isn't recomposited; a still web page doesn't count as a change.
- Expensive work only exists while used: the vertical encoder, person segmentation and each web page. With no preview, stream or recording, screen capture drops to 1 fps and the camera eventually stops.
- The preview renders at its on-screen size and pauses when the window is hidden. Window panels are cached views, so neither preview frames nor meters rebuild them (`vendor/gpui-pre` carries two GPUI performance patches, see its `MIDULIVE.md`).
- Text, countdowns and chat messages are rasterized with CoreGraphics, off the compositing thread.
- Own RTMP/RTMPS client and MP4/FLV muxers: streaming/recording do not use ffmpeg. Media-file playback on Linux optionally uses external `ffmpeg`/`ffprobe` processes for decoding, without linking libavcodec into the app.
- Chat clients and dropped destinations sleep until there is something to do.

## Architecture

```
src/
  config.rs            persistent settings (scenes, sources, destinations, output)
  i18n.rs              English / Spanish UI text
  engine/
    core.rs            compositing thread (two canvases, transitions), encoding, adaptive bitrate, stats
    compositor.rs      Metal → NV12 compositing on macOS; Vulkan/CPU compositing on Linux
    segment.rs         background removal with Vision
    browser.rs         browser source (offscreen WKWebView)
    devices.rs         ScreenCaptureKit (screen, window, audio) and AVFoundation (camera, mic)
    seams.rs           cross-platform capture-session, frame, video/audio-encoder and segmentation traits
    video_encoder.rs   VideoToolbox (H.264 / HEVC)
    enhanced.rs        Twitch Enhanced Broadcasting (multitrack Enhanced RTMP)
    audio.rs           mixer and AAC (AudioToolbox)
    rtmp.rs, flv.rs    RTMP(S) client, FLV / AMF0
    output.rs          multistream fan-out with reconnection
    recorder.rs        MP4 / FLV recording
  twitch/              OAuth (device code), Helix API, IRC chat, chat commands
  youtube/             OAuth (PKCE, local port), Data API, chat polling
  ui/                  GPUI interface
vendor/gpui-pre/       GPUI 0.3.12 with performance patches (see its MIDULIVE.md)
crates/platform/       safe wrappers over macOS frameworks and Linux APIs: all `unsafe` FFI lives here
```

The app crate has no `unsafe` code: `src/main.rs` declares `#![forbid(unsafe_code)]`. Everything that needs it (C calls, Objective-C methods `objc2` doesn't cover yet, delegates, `CVPixelBuffer` memory) lives in `crates/platform`, with a `SAFETY` comment on every block (`cargo clippy -p midulive-platform -- -W clippy::undocumented_unsafe_blocks`).

## Translations

Every visible string carries both languages next to the code that uses it: `tr("Escenas", "Scenes")` for fixed text and `trf!("{n} fuentes", "{n} sources")` for formatted text. Tests run in Spanish. Logs and the `--selftest` / `--import-obs` command-line output are not translated.

## Third-party licenses

[`THIRD_PARTY_LICENSES.md`](../THIRD_PARTY_LICENSES.md) lists the licenses of every Rust crate in the app, the Lucide icons (ISC) and the trademark notice for platform logos; `bundle.sh` copies it into the app. Regenerate it with `./scripts/licenses.sh` (needs `cargo install --locked cargo-about --features cli`). `vendor/gpui-pre` is a copy of GPUI (Apache-2.0) with the changes described in its `MIDULIVE.md`.
