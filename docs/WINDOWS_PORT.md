# AetherCast: Windows port

Based on Midulive by midudev (https://github.com/midudev/midulive). GPL-3.0-only; see LICENSE, NOTICE.md and TRADEMARKS.md.

Status: experimental foundation integrated into `main` on 2026-12-10 via [PR #1](https://github.com/LiliumFra/AetherCast/pull/1), not a working Windows application. Integration was requested by the repository owner before the full Windows graphics and macOS regression checks completed. The original macOS release workflow is retained but cannot publish from this fork.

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

The original monotonic frame-grid calculation is now in `src/timing.rs`, shared by the production engine and the portable suite. The arithmetic and clock origins are preserved. Two new tests cover 24–120 fps, exact boundaries after 24 hours, fractional frame periods and the existing zero-fps fallback. The portable suite including timing passed on Windows, Linux and macOS in run 48464944860; the full inherited app regression remained in progress.

## CI findings

The initial Linux build reached Rust compilation with `--locked`, then failed because `trf!` was outside macro scope in the new crate. The crate now imports its localization module with `#[macro_use]`, matching the original application. The macro fix passed the portable suite on Windows, Linux and macOS in run 48460600497. The timing changes passed Linux in run 48460864788; the other jobs were pending at inspection. See [initial failed job](https://github.com/LiliumFra/AetherCast/actions/runs/48460359557/job/148858869284).

## Phase 2: native Windows GPU discovery

`crates/windows-platform` is an isolated Windows-only FFI boundary using the existing locked `windows` 0.62.2 dependency. DXGI enumerates actual adapters and their vendor/device IDs, LUID, dedicated VRAM, shared memory and software flag. D3D11 probes the feature level of each explicit adapter; individual failures are reported rather than silently choosing another GPU. The probe does not establish hardware encoder or capture availability.

On Windows, run:

```powershell
cargo test --locked -p aethercast-windows-platform
cargo run --locked -p aethercast-windows-platform --example gpu_probe
```

The Windows CI job runs both commands. Compilation and diagnostic execution passed on Windows CI; physical GPU verification remains pending. See [DXGI enumeration](https://learn.microsoft.com/en-us/windows/win32/api/dxgi/nf-dxgi-idxgifactory1-enumadapters1) and [windows-rs D3D11 bindings](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/Direct3D11/fn.D3D11CreateDevice.html).

## Phase 3: owned D3D11 resources

`crates/windows-platform/src/graphics.rs` adds a safe resource boundary around owned COM device and texture interfaces. A specific adapter is selected by its current LUID, with an explicit WARP software path for headless diagnostics. The device requires D3D feature level 11.0 or 11.1. BGRA textures are single-sample, GPU-default usage, render-target and shader-resource capable, with no CPU access flags or cross-device sharing. Allocation rejects zero and oversized dimensions, and native errors propagate. The immediate context is intentionally not exposed until its synchronization contract is designed.

The WARP smoke test allocates a 64×48 native texture, reads back its descriptor dimensions, and rejects invalid sizes. This does not verify image contents, screen capture, GPU compositing, hardware acceleration or encoder interoperability. The WARP test passed on Windows CI. The integration review replaced the DXGI adapter reference conversion with explicit deref coercion, matching the binding inheritance.

CI is now manual only, at the repository owner's request; automatic push and pull-request triggers are disabled until the Windows implementation is complete. See the [D3D11CreateDevice binding](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/Direct3D11/fn.D3D11CreateDevice.html), [CreateTexture2D](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/nf-d3d11-id3d11device-createtexture2d) and [resource usage](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ne-d3d11-d3d11_usage).

## Integration verification

- Merge commit: `c857e02494c57100e9a708103a5c4229edc90ba2`.
- First post-merge [CI run](https://github.com/LiliumFra/AetherCast/actions/runs/48461824575) was queued when inspected. Subsequent documentation commits can supersede that run; consult [Actions](https://github.com/LiliumFra/AetherCast/actions) for the current main revision.
- No Windows desktop executable, release or GPU performance claim is certified.

## Phase 4: DXGI monitor capture (experimental)

`DesktopCapture` explicitly selects a current desktop output by adapter LUID, output index and name, creates a D3D11 device on that adapter, acquires desktop updates using `IDXGIOutputDuplication`, and copies each valid BGRA image into a reusable device-local texture. `Acquired` releases every acquired frame, including error paths. The private immediate context is confined to the session thread; the returned texture is borrowed until the next update. There is one GPU-side copy, not a verified zero-copy pipeline. Native timeouts return no frame, and access loss is propagated to the caller for session recreation.

```powershell
cargo run --locked -p aethercast-windows-platform --example desktop_capture
# Choose the actual listed index, e.g. 0, for a ten-second capture diagnostic:
cargo run --locked -p aethercast-windows-platform --example desktop_capture -- 0
```

The example never saves or sends images. CI enumerates outputs only; actual acquisition requires an interactive desktop. Rotation and separate cursor composition, recovery orchestration, individual window capture (Windows Graphics Capture), hardware encoding and integration into the existing application remain unimplemented. Protected content may be masked by Windows. DXGI QPC ticks are not nanoseconds; a common conversion is provided by QpcClock below, but end-to-end synchronization remains pending.

[Microsoft Desktop Duplication API](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api) · [windows-rs 0.62.2 interface](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/Dxgi/struct.IDXGIOutputDuplication.html).

## Phase 5: WASAPI audio and shared clock (experimental)

The previous DXGI revision passed Windows and Linux CI ([run 48463803476](https://github.com/LiliumFra/AetherCast/actions/runs/48463803476)); this verifies compilation and output enumeration, not interactive capture.

`audio.rs` enumerates active capture and render endpoints, opens only an explicitly selected endpoint in shared mode, and reads native packets from microphone or render-loopback capture. COM initialization, task memory, packet release and stream teardown are managed by ownership guards. Sessions are confined to their opening thread. Packets retain the native mix-format descriptor, frame count, discontinuity and timestamp validity. Silent packets carry an empty payload and a frame count, not synthetic PCM. The mixer must decode the format and synthesize silence. The later recorder accepts AAC-compatible PCM16 via a format converter. Resampling, multiple-source mixing, automatic reconnect and low-latency event-driven workers remain pending.

`clock.rs` converts positive DXGI QPC ticks to 100 ns units using a cached frequency and 128-bit arithmetic, matching the WASAPI clock domain. Tests cover fractional frequency, 24-hour timestamps, invalid video timestamps and the real monotonic counter. This is a shared time domain, not yet an A/V drift correction algorithm.

```powershell
cargo run --locked -p aethercast-windows-platform --example audio_capture
# Opt in to five seconds of packet counting for a listed endpoint:
cargo run --locked -p aethercast-windows-platform --example audio_capture -- 0
```

The diagnostic saves and transmits no audio. CI only enumerates endpoints, and a headless machine can have none. The Windows job in run 48464944860 passed compilation, QPC tests and audio enumeration. Physical audio capture remains unverified.

References: [WASAPI capture](https://learn.microsoft.com/en-us/windows/win32/coreaudio/capturing-a-stream), [loopback](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording), [GetBuffer timestamp and ownership contract](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer), [QPC frequency](https://learn.microsoft.com/en-us/windows/win32/api/profileapi/nf-profileapi-queryperformancefrequency).

## Phase 6: native H.264 MP4 recording (experimental)

`recording.rs` implements a thread-confined Media Foundation sink writer with tightly packed NV12 input, H.264 output and a local MP4 container. COM and Media Foundation startup/shutdown are balanced by ownership guards. Frame size, dimensions, bitrate and rate are validated. Each frame timestamp is derived from its index in 100 ns units, without accumulating rounded durations. Buffer lock/unlock is balanced, errors propagate, and finalization is explicit. Hardware transforms may be permitted by configuration, but selection and performance are not certified. The initial path copies CPU NV12 bytes into an MF buffer; it does not accept D3D textures directly or output encoded elementary-stream packets to RTMP. An optional AAC track is now implemented separately below.

Run on Windows:

```powershell
cargo test --locked -p aethercast-windows-platform native_h264_mp4_round_trip_decodes_all_frames -- --nocapture
```

The new test creates a temporary MP4 with 30 synthetic 320×240 NV12 frames, verifies H.264 stream metadata and decodes all 30 frames via the native source reader; temporary files are removed on test exit. The H.264-only test passed in run 48466142142, before the subsequent AAC and capture integration changes. Media Foundation and its H.264 codec must be available; Windows N editions may require the Media Feature Pack. Existing files are rejected by a preflight check, not an atomic reservation. Use a private output directory. A failed or interrupted recording can leave an incomplete file; crash-resilient recording remains future work.

References: [sink writer tutorial](https://learn.microsoft.com/en-us/windows/win32/medfound/tutorial--using-the-sink-writer-to-encode-video), [H.264 input formats](https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder), [windows-rs 0.62.2 sink writer](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Media/MediaFoundation/struct.IMFSinkWriter.html), [source reader](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Media/MediaFoundation/struct.IMFSourceReader.html).

## Phase 7: integrated monitor recording with optional AAC (experimental)

The Windows job in [run 48466142142](https://github.com/LiliumFra/AetherCast/actions/runs/48466142142) passed 16 portable and 5 native tests, including the 30-frame H.264 MP4 decode round trip. The inherited macOS app had 267 passing, one failing and nine ignored tests: GPU telemetry was unavailable on the virtual runner. The test now checks the no-telemetry contract while retaining the strict physical-hardware mode `AETHERCAST_REQUIRE_GPU_TELEMETRY=1`. These corrections and all Phase 7 changes have not been compiled or tested.

- `src/pixel_conversion.rs`: shared reference BGRA8-to-NV12 converter with BT.709 limited-range coefficients, 2×2 chroma averaging, row-pitch validation and reusable output storage.
- `graphics.rs`: staging readback with automatic unmapping; this performs a GPU-to-CPU transfer, not zero-copy. No claim of real-time performance.
- `audio.rs`: native PCM8/16/24/32 and IEEE float32 normalization to PCM16 for mono/stereo, including supported WAVEFORMATEXTENSIBLE subtypes, silent packets and malformed-length checks.
- `recording.rs`: optional AAC-LC audio track at 44.1 or 48 kHz, explicit input sample count, and color metadata; H.264-only API preserved.
- `examples/record_desktop.rs`: explicit monitor selection, optional one WASAPI endpoint, a fixed 30-fps recording grid, QPC-relative audio trimming/gap filling, a bounded duration and lag guard. No adaptive resampling, multi-source mixing or verified A/V synchronization. Use an SDR, non-rotated monitor; HDR is not automatically detected. The cursor may be absent; capture stops if the size changes. Errors can leave incomplete output files.

```powershell
cargo run --locked -p aethercast-windows-platform --example record_desktop
# Select listed monitor and optionally one listed audio endpoint:
cargo run --locked -p aethercast-windows-platform --example record_desktop -- 0 capture.mp4 10
cargo run --locked -p aethercast-windows-platform --example record_desktop -- 0 capture-audio.mp4 10 0
```

The command writes locally only after explicit monitor selection and output path. It never uploads media. The two new color tests, PCM conversion test and H.264/AAC round-trip test are staged for final manual CI. Windows physical-device testing is mandatory before a supported release.

### Validation policy during integration

Both inherited workflows use `workflow_dispatch` only. Do not start or rerun Actions during incremental implementation. Once the full port is implemented and statically reviewed, run the manual Portable core workflow, fix all failures, and run physical device and end-to-end acceptance tests. Do not release until all applicable gates pass. The repository's main branch remains experimental.

References: [staging texture usage](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ne-d3d11-d3d11_usage), [Map binding 0.62.2](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/Direct3D11/struct.ID3D11DeviceContext.html), [AAC encoder](https://learn.microsoft.com/en-us/windows/win32/medfound/aac-encoder), [WAVEFORMATEXTENSIBLE](https://learn.microsoft.com/en-us/windows/win32/api/mmreg/ns-mmreg-waveformatextensible).

## Phase 8: elementary H.264 and local RTMP publishing (experimental)

The synchronous Microsoft software H.264 MFT in `encoder.rs` accepts tightly packed NV12 and emits encoded access units without an MP4 intermediary. It requests baseline profile to avoid B-frame reordering; output timestamps are in 100 ns units. The implementation drains output, propagates transform errors, releases COM events and buffers, and requires session recreation after terminal errors or unsupported format changes. It does not select asynchronous hardware MFTs.

`src/avc.rs` handles Annex B start codes, one baseline SPS/PPS pair, avcC construction, four-byte NAL length prefixes, IDR gating on initial/configuration changes and bounded input sizes. The packetizer is deliberately not a general AVC parser for arbitrary profiles, parameter-set IDs or reordered pictures.

`stream.rs` reuses the original portable FLV and RTMP implementations. It publishes AVC configuration before the corresponding IDR, validates monotonic timestamps and FLV limits, flushes packets and polls server control messages. The original Phase 8 path was video-only; Phase 9 adds AAC. Publishing remains synchronous with no adaptive bitrate, automatic reconnect or multistream orchestration. Network and encoder failures propagate rather than silently retrying partially sent frames.

```powershell
# On Windows, with a separately configured RTMP server on localhost:
cargo run --locked -p aethercast-windows-platform --example stream_test_pattern -- 10 1935
```

The example now sends only synthetic video and a generated 440 Hz tone to 127.0.0.1; no desktop or microphone access, external destination, or real account credentials. It requires explicit invocation. Tests cover the AVC configuration/IDR contract and native elementary encoder output count and timestamps. The new code and tests are uncompiled; no remote Actions were launched. Playback, sustained streaming, AAC, actual monitor capture into RTMP and hardware acceleration remain unverified.

References: [H.264 MFT](https://learn.microsoft.com/en-us/windows/win32/medfound/h-264-video-encoder), [MFT processing model](https://learn.microsoft.com/en-us/windows/win32/medfound/basic-mft-processing-model), [Annex B sequence header](https://learn.microsoft.com/en-us/windows/win32/medfound/mf-mt-mpeg-sequence-header-attribute), [windows-rs 0.62.2 IMFTransform](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Media/MediaFoundation/struct.IMFTransform.html).

## Phase 9: elementary AAC and desktop RTMP integration (experimental)

- `aac.rs` creates the native synchronous AAC-LC MFT (AACMFTEncoder). PCM16 stereo chunks at 44.1/48 kHz are buffered into 1024-frame blocks; the final block may be padded, and delayed packets are drained. The output media type's HEAACWAVEINFO extension and AudioSpecificConfig must match the selected two-byte LC configuration. No ADTS wrapper is written.
- `stream.rs` adds optional audio to the original video publisher without changing the video-only constructor. It sends AAC configuration before the first compressed audio frame, checks monotonic timestamps independently per track, and terminates the session on errors. Phase 10 adds bounded inter-track ordering; AAC priming compensation remains pending.
- `src/audio_timeline.rs` provides a common checked QPC-to-sample clipping function for recording and streaming; tests cover preroll, overlapping packets, session end and extreme timestamps.
- `stream_desktop.rs` explicitly selects a monitor and optional stereo endpoint, reuses DXGI, NV12 conversion, WASAPI and QPC, and publishes only to localhost. It stops on resolution changes or excessive lag. The existing synthetic pattern diagnostic now publishes both H.264 and AAC.

```powershell
# Enumerate monitors and endpoints without transmitting:
cargo run --locked -p aethercast-windows-platform --example stream_desktop
# Start a separate local RTMP server first, then explicitly select devices:
cargo run --locked -p aethercast-windows-platform --example stream_desktop -- 0 10 1935
cargo run --locked -p aethercast-windows-platform --example stream_desktop -- 0 10 1935 0
```

The stream path currently accepts only stereo 44.1/48 kHz audio, SDR nonrotated monitors, one audio source and software encoding. The diagnostic does not connect to remote destinations. The live path is synchronous and may fall behind on high resolutions or slow networks. Device recovery, network jitter control, AAC priming, audio drift correction, adaptive resampling, live multi-endpoint mixing, hardware encoding and physical playback verification remain pending. No new code has been compiled or executed. Both workflows remain manual.

References: [Microsoft AAC encoder](https://learn.microsoft.com/en-us/windows/win32/medfound/aac-encoder), [windows-rs 0.62.2 AACMFTEncoder](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Media/MediaFoundation/constant.AACMFTEncoder.html), [IMFTransform](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Media/MediaFoundation/struct.IMFTransform.html).

## Phase 10: six new media components (experimental)

1. `src/audio_mix.rs`: bounded PCM16 mono/stereo mixing with independent linear gain, a wide accumulator, and final saturation only. Sources must already share a sample rate and timeline.
2. `src/audio_resample.rs`: packet-continuous rational-phase linear upsampling (8–48 kHz input, up to 48 kHz output). Exact output-count and chunk-boundary tests. It rejects downsampling; linear interpolation is a reference, not a bandlimited production resampler or adaptive clock-drift controller.
3. `src/scene_compose.rs`: CPU SDR BGRA reference compositor with layer ordering, nearest-neighbor scaling, clipping, straight alpha and global opacity. This is not a GPU compositor, color-managed/HDR renderer or integrated scene editor.
4. `windows_list.rs`: local Win32/DWM window enumeration, filtering visible titled non-minimized and non-cloaked windows. HWNDs are ephemeral and titles stay local; no window capture is implemented here.
5. `codec_probe.rs`: enumerate registered hardware MFT candidates for NV12-to-H.264, HEVC and AV1 using MFTEnumEx; RAII releases activation interfaces and task memory. This discovers registered transforms, not successful activation, actual hardware acceleration, specific vendor API support or codec throughput.
6. `src/packet_interleave.rs`: ordered, bounded audiovisual queue integrated into VideoPublisher. Per-track timestamps are nondecreasing; sequence headers precede their own samples. Audio/video heads are merged by timestamp, video-only mode does not wait, both encoders drain before final flush. The queue rejects overflow (32 MiB or 2048 packets) rather than silently dropping data. It deliberately waits for both enabled tracks and does not implement reconnection or adaptive latency.

The synthetic stream diagnostic now composes two BGRA layers, converts to NV12, mixes two generated audio tones (440/660 Hz) at 44.1 kHz, upsamples to 48 kHz and publishes H.264/AAC through the ordered queue. This exercises the new reference modules without touching real devices; runtime playback has not been verified.

```powershell
# Read-only encoder registration diagnostics:
cargo run --locked -p aethercast-windows-platform --example capabilities
# Explicit local window title listing (never enabled in CI):
cargo run --locked -p aethercast-windows-platform --example capabilities -- --windows
# Synthetic A/V integration requires a separate local RTMP server:
cargo run --locked -p aethercast-windows-platform --example stream_test_pattern -- 10 1935
```

Five new portable tests cover mixing saturation/layout, resampling packet independence, clipped composition, ordered headers and bounded packet capacity. These and the new diagnostics remain uncompiled/unexecuted. CI is manual-only and prepared to run the codec discovery example without window titles, capture or network streaming.

References: [MFTEnumEx and ownership](https://learn.microsoft.com/en-us/windows/win32/api/mfapi/nf-mfapi-mftenumex), [Windows enumeration sample](https://github.com/microsoft/Windows.UI.Composition-Win32-Samples/blob/master/cpp/ScreenCaptureforHWND/ScreenCaptureforHWND/Win32WindowEnumeration.h), [windows-rs 0.62.2 EnumWindows](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/UI/WindowsAndMessaging/fn.EnumWindows.html), [linear interpolation limitations](https://www.dsprelated.com/freebooks/pasp/Linear_Interpolation_Resampling.html).

## Phase 11: native Windows video, multi-endpoint audio and recovery (experimental)

The six Phase 10 follow-ups are implemented as code, but have not been compiled or validated.

| Component | Implemented contract | Remaining validation / limitations |
| --- | --- | --- |
| `window_capture.rs` | WGC capture of an explicitly selected HWND and process; free-threaded frame pool, resize recreation, closed event, owned BGRA copy and default Windows capture indicator | Interactive Windows 10/11, protected/minimized windows, DPI, driver behavior; no desktop fallback |
| `gpu_video.rs` (conversion) | D3D11 video processor RGB full-range BT.709 to studio-range NV12, format and color-space capability checks, native surface output | Verify pixels against CPU reference; allocation and processor reuse/performance not yet optimized |
| `gpu_video.rs` (composition) | Native video processor with same-device layers, destination rectangles, scaling and global alpha, driver capability checks | Same-sized input textures, in-bounds rectangles, no per-pixel alpha guarantee, no scene editor or cross-device import |
| `hardware_encoder.rs` | Explicit registered H.264 CLSID activation, asynchronous MFT input/output/drain events, CPU NV12 or same-device DXGI surfaces via device manager | Requires a compatible physical driver; rejects ambiguous CLSIDs, unsupported stream IDs and non-D3D-aware MFTs; HEVC/AV1 and direct vendor SDKs remain pending |
| `live_mix.rs` | Up to eight explicitly selected WASAPI devices, mono/stereo at 48 kHz, QPC-relative gap fill, bounded queues, independent gain and configurable output delay | Real endpoint drift, event-driven capture, resampling other device rates, device recovery and latency measurement |
| `reconnect.rs` | Bounded retry/backoff on typed transient I/O errors; fresh encoder and media epoch after reconnect; no stale packet replay | Fault-injection and end-to-end testing, adaptive bitrate, credential failures, cancellation and independent network worker |

The video path accepts a fresh NV12 surface through MFCreateDXGISurfaceBuffer without explicit CPU mapping; it is not a measured zero-copy guarantee. Hardware encoder output is elementary H.264 and has not yet replaced the software encoder in the RTMP publisher or MP4 recorder. The compositor can process two same-size input textures and scale their destination rectangles; driver capability checks fail explicitly instead of selecting a CPU substitute. D3D11 resources and asynchronous transforms have explicit lifetimes.

The reconnect controller preserves typed EOF/timeout errors in the inherited RTMP client. A two-second buffered-media duration guard complements the existing packet/byte limits. This is latency protection, not adaptive bitrate or a congestion-control algorithm. The multi-endpoint desktop diagnostic uses the existing CPU NV12/software RTMP route and resets the mixer timeline on each successful reconnect.

```powershell
# Enumerate GPU and hardware encoder candidates only:
cargo run --locked -p aethercast-windows-platform --example native_video
# Local window titles (explicit opt-in); then select actual window and GPU indices:
cargo run --locked -p aethercast-windows-platform --example native_video -- --windows
cargo run --locked -p aethercast-windows-platform --example native_video -- --window 0 0
# Native two-layer synthetic composition, NV12 conversion, optional selected MFT:
cargo run --locked -p aethercast-windows-platform --example native_video -- --gpu 0
cargo run --locked -p aethercast-windows-platform --example native_video -- --gpu 0 0
# List devices without recording or sending:
cargo run --locked -p aethercast-windows-platform --example stream_desktop_multi
# Explicit local RTMP only, two selected audio endpoints (gain in permille):
cargo run --locked -p aethercast-windows-platform --example stream_desktop_multi -- 0 10 1935 0:1000 1:500
```

The hardware diagnostic attempts to encode 30 synthetic surfaces and checks compressed output count and nonempty packets. It does not certify decoding quality or performance. No diagnostic has run. All examples are included in the existing manual compile gate; hardware and capture commands are not executed automatically. New retry tests and the extended interleaver duration test await compilation. No GitHub Actions were dispatched.

References: [WGC frame pool](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.direct3d11captureframepool.createfreethreaded), [WGC interop bindings](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/System/WinRT/Graphics/Capture/struct.IGraphicsCaptureItemInterop.html), [D3D11 video processor](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/nn-d3d11-id3d11videocontext), [async MFTs](https://learn.microsoft.com/en-us/windows/win32/medfound/asynchronous-mfts), [DXGI surface buffer](https://learn.microsoft.com/en-us/windows/win32/api/mfapi/nf-mfapi-mfcreatedxgisurfacebuffer), [WASAPI capture](https://learn.microsoft.com/en-us/windows/win32/coreaudio/capturing-a-stream).

## Phase 12: camera/file sources and hardware RTMP integration (experimental)

- `video_source.rs` enumerates video capture devices without activating them, opens a selected symbolic link, or opens an explicitly chosen existing filesystem file through a read-only MF byte stream. The source reader selects only video, requests NV12 and allows advanced video processing when needed. It returns owned frames with original 100 ns timestamps, negotiated dimensions, rational frame rate, and available matrix/range metadata. A type change refreshes format metadata. Padded or incompatible linear buffers are rejected; 2D buffers use contiguous copy. Device shutdown follows reader release.
- `stream.rs` preserves the software constructor and adds explicit hardware selection through `connect_hardware`. The encoder accepts CPU NV12 or same-device surfaces, validates the negotiated Annex B sequence header when available, and reuses the baseline AVC packetizer and bounded A/V interleaver. Unsupported profiles, reordering, or incompatible hardware fail explicitly; no implicit software fallback.
- `stream_hardware.rs` exercises synthetic GPU composition, fresh NV12 surfaces, hardware H.264 and AAC through localhost RTMP.
- `stream_window_hardware.rs` connects an explicitly selected WGC window to GPU NV12 conversion, hardware H.264 and localhost RTMP, video-only. A resize or closure ends the diagnostic rather than implicitly capturing the desktop. Fresh output surfaces prevent reuse while the asynchronous MFT retains samples.

```powershell
cargo run --locked -p aethercast-windows-platform --example media_source
cargo run --locked -p aethercast-windows-platform --example media_source -- --camera 0
cargo run --locked -p aethercast-windows-platform --example media_source -- --file input.mp4
cargo run --locked -p aethercast-windows-platform --example stream_hardware
# With a separately started local RTMP server and valid selected GPU/MFT indices:
cargo run --locked -p aethercast-windows-platform --example stream_hardware -- 0 0 10 1935
cargo run --locked -p aethercast-windows-platform --example stream_window_hardware -- --windows
cargo run --locked -p aethercast-windows-platform --example stream_window_hardware -- 0 0 0 10 1935
```

A new integration test creates a 30-frame MP4 and reads it through the actual VideoSource implementation, checking packed NV12 length, monotonic timestamps and stable EOS. Temporary files are deleted. No Actions or physical-device tests ran.

Limitations: camera/file reads are synchronous and may block on a driver. These sources are not yet wired into the production scene graph, have no playback scheduling/seek, no file audio, and no verified color management or camera-mode selection. Hardware RTMP is experimental, Baseline Annex B only, with no dynamic format changes or verified decoder playback. Hardware reconnect and adaptive bitrate remain pending. WGC hardware stream currently video-only. All capture/stream diagnostics are explicit opt-in, and stream examples target only localhost. Existing manual CI builds all examples.

References: [MF capture](https://learn.microsoft.com/en-us/windows/win32/medfound/audio-video-capture-in-media-foundation), [source reader](https://learn.microsoft.com/en-us/windows/win32/medfound/processing-media-data-with-the-source-reader), [advanced video processing](https://learn.microsoft.com/en-us/windows/win32/medfound/mf-source-reader-enable-advanced-video-processing), [Annex B sequence header](https://learn.microsoft.com/en-us/windows/win32/medfound/mf-mt-mpeg-sequence-header-attribute).

## Backend backlog (not implemented)

- Audit all direct platform/framework calls in engine, UI, configuration and selftest. Record contracts, resource lifetimes, frame layout and timing assumptions.
- Validate GPUI Windows backend and local patches before committing to UI architecture.
- Validate DXGI and Windows Graphics Capture on physical hardware; integrate GPU composition into the production scene graph and design shared/cross-adapter texture ownership.
- Validate multi-endpoint WASAPI capture and mixer on physical hardware; implement bandlimited/adaptive resampling, event-driven capture, clock drift correction and recovery.
- Validate integrated H.264/AAC MP4 and RTMP publishing; validate inter-track buffering, implement encoder priming handling, validate hardware H.264 surface encoding and RTMP integration, implement HEVC/AV1, vendor-specific selection and adaptive bitrate.
- Validate native camera/file sources; add playback scheduling, file audio, camera mode selection, scene integration, shared textures and preview; measure GPU/CPU transfers.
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
cargo run --locked -p aethercast-windows-platform --example stream_file -- input.mp4 10 1935
```

También se corrigieron los campos de color ausentes en VideoFormat, se excluyó el proceso propio del listado de ventanas y se limitó la copia WGC a ContentSize para no copiar píxeles indefinidos del pool. Referencia: [Microsoft WGC](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture), [windows-rs 0.62.2 CopySubresourceRegion](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/Direct3D11/struct.ID3D11DeviceContext.html). Los cambios están pendientes de compilación y pruebas; Actions sigue manual.

## Phase 13: Windows UI integration branch (experimental)

This branch starts from AetherCast main at 7cdb30d and does not import or replace the community fork. The architecture was informed by the inspected GPL-3.0 community port at [jonathanmanchego/midulive@c2d4ad9](https://github.com/jonathanmanchego/midulive/tree/c2d4ad9bbf133b62d1d7cf4514d1055cde09fbef), especially its DirectWrite/Direct2D/WIC text rasterizer and GPUI initialization. New source code retains the original license and explicitly documents the reference.

- `overlay.rs` renders bounded Unicode text with DirectWrite and a software Direct2D/WIC render target. It converts premultiplied BGRA into straight-alpha BGRA for the existing CPU compositor. It also decodes the first frame of a selected existing image file into straight-alpha BGRA via WIC. Text wrapping and clipping use the fixed output rectangle; no animated images, EXIF orientation or ICC color management.
- `stream_test_pattern.rs` includes a native text layer. `record_scene.rs` combines an explicit image and text into a 1280×720 SDR MP4 locally. Two native tests cover text transparency/composition and WIC decoding of an exactly specified generated BMP, with temporary files cleaned up.
- `studio_ui.rs` is an opt-in GPUI capability inspector. It counts adapters, monitors, audio endpoints, cameras and registered H.264/HEVC/AV1 MFTs; refresh work is scheduled on the background executor rather than blocking the UI thread or initializing a new MTA on its STA thread. No devices are activated or captured, no stream/recording starts, and errors remain visible. The existing gpui-kit 0.10.0 dependency is reused as an optional feature. The window includes the original required attribution. It is not the production scene editor or a replacement for the macOS application.
- `graphics.rs` exposes explicit video-capable creation with D3D11_CREATE_DEVICE_VIDEO_SUPPORT for GPU composition and hardware WGC encoding. Ordinary capture and WARP creation keep their original flags. Failure to request the video-capable device is explicit; no implicit software substitution.

On a Windows system with the MSVC toolchain, run from this branch:

```powershell
cargo run --locked -p aethercast-windows-platform --features studio-ui --example studio_ui
cargo run --locked -p aethercast-windows-platform --example record_scene -- image.png scene.mp4 "AetherCast" 3
cargo test --locked -p aethercast-windows-platform overlay::tests
```

The manual workflow now includes compilation of the optional studio example without opening it. No workflow has been dispatched; no new Rust code has been compiled here. Cargo is unavailable locally and GitHub DNS resolution fails. The lockfile addition is hand-edited and must be verified with Cargo. No hardware, UI or runtime performance is certified. The community fork remains read-only; main and upstream/windows-backend are unchanged until the integration branch is validated. WebView2, Windows ML, production scene editor, full GPUI engine integration, branded installer and independent release remain pending.

References: [WIC and Direct2D alpha formats](https://learn.microsoft.com/en-us/windows/win32/direct2d/supported-pixel-formats-and-alpha-modes), [DirectWrite factory](https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Graphics/DirectWrite/struct.IDWriteFactory.html), [D3D11 device flags](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ne-d3d11-d3d11_create_device_flag), [MF DXGI device manager](https://learn.microsoft.com/en-us/windows/win32/api/mfobjects/nn-mfobjects-imfdxgidevicemanager).

## Phase 14: interactive monitor recording in the GPUI preview

The studio now has a real video-only recording control. Device enumeration returns monitor descriptors; the user must select a monitor and press Record 10 seconds. The output directory is the current working directory, displayed before recording. Each recording creates a new unique session directory with recording.mp4; no existing session is overwritten. No network or microphone is accessed.

`studio_record.rs` keeps capture, D3D readback and the Media Foundation sink writer on a dedicated native worker. No COM interface crosses threads. The worker revalidates the selected monitor descriptor, rejects unsupported rotation, assumes SDR (HDR is not detected), waits up to five seconds for the initial frame and submits video at a fixed 30 fps with 6 Mb/s H.264 software encoding. Cancellation is cooperative, checked between frames; once writing starts at least one frame is submitted before normal finalization. A two-second lag guard ends and attempts to finalize a partial recording. Native calls may block; cancellation cannot interrupt a hung driver.

The UI polls atomic frame counts and joins only finished workers. Stop and save requests cancellation; completion/error and the output path are displayed after the writer is finalized. Normal window close while a job is active requests stop and is vetoed until completion; close again after the result. Forced termination or a driver/encoder failure can leave an incomplete MP4, identified by the error path. No success is reported without successful Finalize. Recording is experimental, does not include audio, preview, HDR conversion, hardware encoding, an editable output folder or a full scene editor.

```powershell
cargo run --locked -p aethercast-windows-platform --features studio-ui --example studio_ui
cargo test --locked -p aethercast-windows-platform studio_record::tests
```

Two tests check rejection before worker creation and pre-cancellation without any device access or output file. No Actions or tests were run. Manual acceptance: choose a nonrotated SDR monitor; record a full ten-second clip, then stop a second clip early; confirm both decode and verify dimensions, duration and no audio. Try closing during recording and verify the close is deferred; unplug or resize a display and verify errors, and verify prior files are preserved. The original macOS app and upstream contribution remain unchanged.

Reference: [IMFSinkWriter::Finalize](https://learn.microsoft.com/en-us/windows/win32/api/mfreadwrite/nf-mfreadwrite-imfsinkwriter-finalize).

## Phase 15: audiovisual recording controls

The GPUI preview now selects up to eight explicit audio endpoints and shows their Windows friendly names (read-only MMDevice property store; opaque ID fallback). The underlying capture descriptor remains unchanged. Device refresh clears all selections, and the worker revalidates current monitor and audio endpoint identities before opening them. Audio is disabled by default; a selected endpoint with 0% gain is still captured but muted in the mix.

Controls: 10/30/60-second duration, 24/30/60 fps, 3/6/12 Mb/s video bitrate, and per-source 0/50/100/150/200% gain. Options are locked during a job. The original video-only constructor remains available. Recording uses the selected SDR monitor, software H.264 and an optional single mixed AAC-LC stereo track at 48 kHz/128 kb/s. Sources must have native mono/stereo 48 kHz mix formats; unsupported devices fail explicitly. No adaptive resampling or guaranteed real-time 60 fps.

The recording worker restarts the QPC mixer timeline after writer initialization. The 100 ms mixer delay is drained at the end, including early Stop, to match submitted video duration. Audio emission is capped by the number of written video frames; input queue horizon is independent of this moving cap, preserving future samples within its two-second bound. A 500 ms cooperative tail deadline prevents indefinite waiting between native calls; if exceeded, the worker attempts MP4 finalization and reports failure with the partial path. Driver calls may block. The result reports submitted video/PCM frame counts, discontinuities, missing timestamps and missing source frames. It is not a measurement of decoded AAC duration, encoder priming or actual A/V sync.

Tests: expanded existing recording validation test (FPS, bitrate, duplicate endpoints, gain and audio frame count); preserved pre-cancellation test; added mixer horizon regression test. All are pending execution. Manual acceptance must verify a video-only recording, separate microphone and loopback, both mixed, 0% gain, every preset, early Stop, unavailable device and a successful decode of each resulting file. Validate actual A/V drift and latency with hardware. The output folder remains the current working directory; no GUI preview, file chooser, editor, network stream or persistent preferences yet.

Reference: [PKEY_Device_FriendlyName](https://learn.microsoft.com/en-us/windows/win32/coreaudio/pkey-device-friendlyname), [WASAPI timestamp contract](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer). No Actions dispatched; no new compilation or runtime checks.

## Phase 16: upstream and community commit review (2026-12-10)

The original repository advanced from 36a3769 to [83b84b8 (v0.2.0)](https://github.com/midudev/midulive/commit/83b84b84b194dbd9a3a1e786b4e5a3417411cf80). Four new upstream commits were identified. The Windows port branches of the two community contributors were inspected separately from their default branches.

| Source | Decision |
| --- | --- |
| [midudev/midulive@59685e3](https://github.com/midudev/midulive/commit/59685e312c082681fc9ef36c22fc72f4dce99f06) | Import the eight changed Rust files exactly after verifying their pre-change blob SHAs against the fork; adapt the guide without overwriting fork branding. This is macOS-only notification privacy, including its configuration and regression test. |
| [midudev/midulive@59f1fd8](https://github.com/midudev/midulive/commit/59f1fd81fcd47ef49670cc14f51937d4f0205639) | Do not import maintainer-specific signing, notarization or publishing; preserve manual CI and independent branding. |
| [midudev/midulive@7478974](https://github.com/midudev/midulive/commit/7478974bc0cb720cd2d67c7859923903a2a67852) | Do not import Cloudflare Worker deployment to midu.live. |
| [midudev/midulive@83b84b8](https://github.com/midudev/midulive/commit/83b84b84b194dbd9a3a1e786b4e5a3417411cf80) | Do not adopt upstream release tag or claim version 0.2.0 parity. |
| [jonathanmanchego/midulive@c2d4ad9](https://github.com/jonathanmanchego/midulive/commit/c2d4ad9bbf133b62d1d7cf4514d1055cde09fbef) | Adapt Ctrl conventions to the GPUI preview: Ctrl+Shift+R stops an active recording only. No keyboard shortcut can start an unexpected recording. Inspect the port's WGC pending-frame approach and adapt our pull model to consume up to four available frames, retaining the newest; no unbounded polling. |
| [rodrigobustamante/midulive@ca7e277](https://github.com/rodrigobustamante/midulive/commit/ca7e277a18857a0b1ebc37047ea01c68af055deb) | Adapt the GPU telemetry test so a missing counter is accepted only on GitHub Actions and never with AETHERCAST_REQUIRE_GPU_TELEMETRY set. Keep our no-counter diagnostic assertion. Do not disable local path tests merely to get a green CI. |

The Windows preview now warns that monitor capture can expose notifications, and recommends Windows Do not disturb before recording. It does not attempt to exclude or manipulate third-party windows; no equivalent to the macOS exclusion guarantee is claimed. See [SetWindowDisplayAffinity limitations](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowdisplayaffinity). The shortcut follows [GPUI keyboard conventions](https://gpui-kit.com/docs/keybinding/) and the community implementation using the same GPUI version. Physical window/frame timing and shortcut focus remain unverified.

Adapted the community [package.ps1](https://github.com/jonathanmanchego/midulive/blob/c2d4ad9bbf133b62d1d7cf4514d1055cde09fbef/scripts/package.ps1) into an independent local preview packager, with no upstream trademarks as product branding, no OAuth credentials, no signing identity, no installer, no network publication and no removal of earlier packages. It builds the explicit optional studio example with the MSVC x64 target, copies the existing notices and source revision, and creates a ZIP plus SHA-256 in a unique dist directory. Third-party notices still need regeneration and verification; this is for local evaluation only, not a distributable release.

```powershell
powershell -NoProfile -File scripts/package-windows-preview.ps1
```

All new changes are uncompiled and untested. The PowerShell script has not been executed. No Actions, tags, releases or original-repository writes were initiated. The branch remains isolated from main and upstream/windows-backend. Source review is not an assertion that the external port's reported tests reproduce here.
