# AetherCast: Windows port

Based on Midulive by midudev (https://github.com/midudev/midulive). GPL-3.0-only; see LICENSE, NOTICE.md and TRADEMARKS.md.

Status: development branch, not a working Windows application. The original macOS release workflow is retained but cannot publish from this fork.

## Inspected baseline

Upstream commit 36a3769b5fbed539c5038f538d787c41d3241ac5.
Initial inspection covered Cargo manifests/lock, main.rs, platform/lib.rs, i18n.rs, FLV/RTMP imports and test structure, documentation, release workflow and GPUI patch notes. Full repository audit and physical-device testing remain pending.

## Phase 0: real portable validation

The aethercast-portable-core workspace member compiles the existing production source via path modules (no copied implementation or mocks). Existing localization, AMF/FLV and RTMP tests can run without Apple capture/compositing frameworks. The system language implementation retains NSLocale on macOS and uses sys-locale elsewhere; sys-locale was already present in the upstream lockfile. The lockfile changes are hand-edited and must be checked by Cargo in CI. This is a validation boundary, not yet the final shared engine architecture.

Run on a Rust stable installation:
```sh
cargo test --locked -p aethercast-portable-core
# macOS only:
cargo test --locked -p midulive
```

## Phase 1: shared frame timing

The original monotonic frame-grid calculation is now in `src/timing.rs`, shared by the production engine and the portable suite. The arithmetic and clock origins are preserved. Two new tests cover 24–120 fps, exact boundaries after 24 hours, fractional frame periods and the existing zero-fps fallback. CI must confirm them before merging.

## CI findings

The initial Linux build reached Rust compilation with `--locked`, then failed because `trf!` was outside macro scope in the new crate. The crate now imports its localization module with `#[macro_use]`, matching the original application. The macro fix passed the portable suite on Windows, Linux and macOS in run 48460600497. The timing changes passed Linux in run 48460864788; the other jobs were pending at inspection. See [initial failed job](https://github.com/LiliumFra/AetherCast/actions/runs/48460359557/job/148858869284).

## Phase 2: native Windows GPU discovery

`crates/windows-platform` is an isolated Windows-only FFI boundary using the existing locked `windows` 0.62.2 dependency. DXGI enumerates actual adapters and their vendor/device IDs, LUID, dedicated VRAM, shared memory and software flag. D3D11 probes the feature level of each explicit adapter; individual failures are reported rather than silently choosing another GPU. The probe does not establish hardware encoder or capture availability.

On Windows, run:

```powershell
cargo test --locked -p aethercast-windows-platform
cargo run --locked -p aethercast-windows-platform --example gpu_probe
```

The Windows CI job runs both commands. Compilation and physical GPU verification of this new module are pending. See [DXGI enumeration](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-idxgifactory1-enumadapters1) and [windows-rs D3D11 bindings](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/Direct3D11/fn.D3D11CreateDevice.html).

## Backend backlog (not implemented)

- Audit all direct platform/framework calls in engine, UI, configuration and selftest. Record contracts, resource lifetimes, frame layout and timing assumptions.
- Validate GPUI Windows backend and local patches before committing to UI architecture.
- Design safe platform-neutral ownership of GPU frames and device sessions. Prototype D3D11 with Windows Graphics Capture and DXGI fallback.
- Enumerate audio devices and implement WASAPI capture and loopback, clock synchronization and recovery.
- Evaluate Media Foundation hardware MFTs and vendor encoders for H.264/HEVC; establish software fallback.
- Add native camera/video capture, shared textures, rendering and preview; measure GPU/CPU transfers.
- Implement browser source, text, background segmentation, and device recovery; verify dual canvases.
- Preserve RTMP(S), muxing, recording, chat and OAuth. Use independent OAuth registrations; never reuse original credentials.
- Replace name/icon/bundle identifiers and preserve required attribution before distribution. Original-branded release publication is now gated to upstream; a separate verified AetherCast release pipeline remains required.
- Test actual Windows 10/11 x64 physical hardware; CI Windows Server test success does not certify capture, GPU encoding, Windows client compatibility or streaming.
- Package only after end-to-end validation; do not label incomplete builds as releases.

## References (2026-12-09)

- https://docs.rs/sys-locale/latest/sys_locale/
- https://learn.microsoft.com/en-us/windows/win32/medfound/audio-video-capture-in-media-foundation
- https://learn.microsoft.com/en-us/windows/win32/medfound/hardware-mfts
- https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording
- https://github.com/actions/runner-images

Native API choices are candidates, not final architecture. No benchmark or hardware compatibility claims have been measured.
