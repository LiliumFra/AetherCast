# Multiplatform integration sources

AetherCast is an independent project based on Midulive. The history and
license notices in this repository record the original authorship. These
refs record technical provenance, not an endorsement or a compatibility claim.

| Target | Upstream | Ref | Pinned source | AetherCast staging |
| --- | --- | --- | --- | --- |
| Linux | [nglmercer/midulive](https://github.com/nglmercer/midulive/pull/1) | `devin/1796891266-linux-port-base` | `fabb673b9ded05553aaa64ff2829afe41c9757aa` | `integration/ngl-linux` |
| Windows | [ElegantCatterpillar/midulive](https://github.com/ElegantCatterpillar/midulive/tree/feat/windows) | `feat/windows` | `2f876cdffc7cceb4d206091e8dec8e31a3497171` | `integration/elegant-windows` |
| Original | [midudev/midulive](https://github.com/midudev/midulive) | `main` | Fork ancestry | Review changes before merging |

Fetch those refs and compare with the pinned commits before bringing in new
changes. Never reset a branch to a donor tip or copy a donor release workflow,
OAuth identity, signing identity or distribution assets as AetherCast.

Linux staging preserves the portable Rust core and the existing standalone
Windows package. The native Linux/Windows frontends remain in separate
integration branches; they have not yet been consolidated into one executable.
Do not infer native validation from the presence of a backend. Validate Wayland
with explicit ScreenCast consent, X11 capture independently, MP4 playback, and
local RTMP. Test hardware encoders with actual supported hardware and run macOS
regressions before moving to main. Inspect the bundled model and vendored code
provenance before distribution. AetherCast's updater stays disabled until it has
a signing identity of its own; Actions are manual.
