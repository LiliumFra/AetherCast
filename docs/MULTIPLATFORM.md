# One AetherCast on main

`main` is the eventual source of all Windows, Linux and macOS builds. Platform
specific dependencies are selected by the Rust target, not by separate product
branches or by enabling multiple native backends in one binary. Use the same
workspace, lockfile, scene model, configuration, UI, recorder and streaming
protocol. A Windows artifact is built on Windows; so are the corresponding Linux
and macOS artifacts on their hosts.

## Imported history and upstream tracking

| Platform | Source ref | Original head | Current integration evidence |
| --- | --- | --- | --- |
| Windows | [ElegantCatterpillar/midulive:feat/windows](https://github.com/ElegantCatterpillar/midulive/tree/feat/windows) | `2f876cdffc7cceb4d206091e8dec8e31a3497171` | [Windows import](https://github.com/LiliumFra/AetherCast/commit/6b29d4a6980bbc40cd86c6804a0a8d3f504af261) |
| Linux | [nglmercer/midulive:devin/1796891266-linux-port-base](https://github.com/nglmercer/midulive/pull/1) | `fabb673b9ded05553aaa64ff2829afe41c9757aa` | [Linux import](https://github.com/LiliumFra/AetherCast/commit/9961d790d59e7efb5942bc6cadab3a0ad53b7d3d) |
| macOS | [midudev/midulive:main](https://github.com/midudev/midulive) | Original Git ancestry | Preserve the existing native app and regression suite |

Keep those inputs pinned and compare upstream progress by commit. Do not publish
the two integration snapshots as separate products. Retain the legal notices and
origin history, not upstream signing, credentials, or release workflows.

## Merge order

1. Promote independently tested portable pieces first: protocol, packetization
   and Linux portal checks. The portal examples inspect consent capabilities;
   they do not start screen or audio capture.
2. Reconcile target-specific manifests into one lockfile. Put ScreenCaptureKit
   and Metal on macOS, D3D11 and Media Foundation on Windows, and portal/PipeWire
   or X11 plus Vulkan on Linux. Use
   [Cargo target-specific dependencies](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#platform-specific-dependencies).
3. Reconcile the capture and encoder interfaces in the common engine. Use the
   Linux import's `seams.rs` as a starting point, preserving native frame
   ownership rather than silently reading back GPU frames. Adapt Windows at the
   platform boundary. Keep GPU implementations native and scene orchestration,
   media timing, output and GPUI controls shared. Report unavailable codecs,
   devices and capabilities explicitly.
4. Reconcile recording, preview, setup and packaging around that engine. The
   same application target must be buildable from the same commit. Do not
   substitute individual examples, stubs or a build-only check for native
   verification.

The first three-way integration check exposed 21 paths with conflicts, notably
the manifests, entry point, capture/audio/compositor and GPUI settings. Do not
resolve these by globally preferring a donor: it can silently replace another
platform's implementation. Those conflicts are not resolved by this record.

## Before native platform promotion

- **Windows x64 MSVC:** launch; capture and compose a consented window or
  monitor; record MP4 with audio; stream to local RTMP and reconnect. Track
  Windows 10/11 and GPU/encoder validation separately.
- **Linux:** run the same checks in a real Wayland session with explicit portal
  selection and separately in X11. Check cancellation and closed-session
  behavior, and do not silently fall back from a Wayland refusal.
- **macOS ARM64:** run the native regression suite and exercise capture, audio,
  MP4 and RTMP on the same source revision.

Keep CI manual. Report separately what compiles, what runs, and what was
verified with hardware. No automatic releases while these gates remain open.
