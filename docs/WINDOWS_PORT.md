# AetherCast: Windows port

Based on Midulive by midudev (https://github.com/midudev/midulive). GPL-3.0-only; see LICENSE, NOTICE.md and TRADEMARKS.md.

Status: development branch, not a working Windows application. The original macOS release workflow is unchanged.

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

## Backend backlog (not implemented)

- Audit all direct platform/framework calls in engine, UI, configuration and selftest. Record contracts, resource lifetimes, frame layout and timing assumptions.
- Validate GPUI Windows backend and local patches before committing to UI architecture.
- Design safe platform-neutral ownership of GPU frames and device sessions. Prototype D3D11 with Windows Graphics Capture and DXGI fallback.
- Enumerate audio devices and implement WASAPI capture and loopback, clock synchronization and recovery.
- Evaluate Media Foundation hardware MFTs and vendor encoders for H.264/HEVC; establish software fallback.
- Add native camera/video capture, shared textures, rendering and preview; measure GPU/CPU transfers.
- Implement browser source, text, background segmentation, and device recovery; verify dual canvases.
- Preserve RTMP(S), muxing, recording, chat and OAuth. Use independent OAuth registrations; never reuse original credentials.
- Replace name/icon/bundle identifiers and preserve required attribution before distribution. Disable original-branded release publication before any new release.
- Test actual Windows 10/11 x64 physical hardware; CI Windows Server test success does not certify capture, GPU encoding, Windows client compatibility or streaming.
- Package only after end-to-end validation; do not label incomplete builds as releases.

## References (2026-12-09)

- https://docs.rs/sys-locale/latest/sys_locale/
- https://learn.microsoft.com/en-us/windows/win32/medfound/audio-video-capture-in-media-foundation
- https://learn.microsoft.com/en-us/windows/win32/medfound/hardware-mfts
- https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording
- https://github.com/actions/runner-images

Native API choices are candidates, not final architecture. No benchmark or hardware compatibility claims have been measured.
