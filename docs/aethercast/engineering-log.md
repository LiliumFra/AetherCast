# AetherCast engineering log

Based on Midulive by midudev (https://github.com/midudev/midulive).

## 2026-12-10: restore the portable integration build

Inspected fork refs: main `7cdb30d`, integration/windows-ui `4b2ec51`,
upstream/windows-backend `b796d52`. External heads checked: Midulive
`83b84b8`, jonathanmanchego/windows-port `c2d4ad9` and
rodrigobustamante/chore/windows-phase-0 `ca7e277`. These are ref checks,
not an audit of the latest external diffs. No external code imported.

On Linux x86_64, Rust 1.95.0 reproduced E0282/E0283 in the RTMP poller's
error accumulator. Giving it its intended anyhow result type restores
compilation and leaves the typed I/O error in the error chain.

A Rust preflight example now distinguishes Linux session types without
opening a portal, permission prompt, display, or device. It never infers
X11 from DISPLAY when Wayland is declared, and reports an ambiguous
environment rather than silently choosing when both sockets are advertised.
The [ScreenCast portal specification](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)
defines the consent-mediated route. This probe is not a capability or
capture test. Run it with:

    cargo run --locked -p aethercast-portable-core --example linux_session_probe

Checks on Linux: cargo check, build, 29 tests (26 library + 3 preflight),
and Clippy succeeded; Clippy reports three existing library warnings.
Rustfmt passed on the example; the package-wide format check still fails
on inherited files. No Windows/macOS GUI, hardware capture, or release
was tested. Workflows on the integration branch are manual; the
upstream-facing branch's inherited release workflow has an automatic trigger
and was not modified.

Next: compare Windows integration and community diffs, then cross-check
the GPUI target. For Linux, add a ScreenCast property probe on the user
bus before implementing consent/session handling and PipeWire frames.
