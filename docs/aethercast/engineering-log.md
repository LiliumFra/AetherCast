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

## 2026-12-10 19:00 UTC: inspect ScreenCast capabilities without capture

The Linux diagnostic calls D-Bus Properties.Get for AvailableSourceTypes
through busctl on the current user's bus. It disables activation and
interactive authorization, uses a two-second call timeout, and never calls
CreateSession, Start, or PipeWire. Missing or malformed replies are reported
as unverified, not as an empty set of capabilities. Unknown bits are
reported without assigning capabilities to them.

```sh
cargo run --locked -p aethercast-portable-core --example linux_screencast_probe
```

References: [ScreenCast property and bitmask](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html)
and [busctl call options](https://www.freedesktop.org/software/systemd/man/latest/busctl.html).
Linux: check, build, Clippy and 32 tests passed; rustfmt passed on this
example. The fixture process verified the request arguments and a variant
reply. A real call on this host could not reach a portal and returned
unverified. Real desktop permissions, PipeWire, and capture remain untested.

Rechecked original `83b84b8` (version bump), Jonathan `c2d4ad9` (reviewed
Windows Ctrl bindings and configurable Twitch client), Rodrigo `ca7e277`
(platform-dependent assertions). No upstream code imported. Windows GNU
cross-check installed the Rust target but stopped in aws-lc-sys because the
MinGW C compiler is missing. No Windows UI, hardware, or macOS runtime
was tested. Next: obtain a verified user-space cross-toolchain or Windows
runner; exercise the portal on a real Wayland desktop with explicit consent.

### Linux: preflight validation for ScreenCast selection

- Added a safe Rust validator for one-shot `SelectSources` options. It rejects zero, unknown or unavailable source flags and cursor modes that cannot be verified. Version 1 uses the hidden default without sending a v2-only key. It never opens or restores a session or claims permission.
- Reference: [XDG ScreenCast interface](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#selectsources), including the advertised cursor flags and interface-version requirements.
- Upstream main and the two tracked Windows ports are unchanged from the preceding check. This increment imports no upstream code.
- Linux validation covers the validator and portable core only. Live Wayland capture, Windows and macOS are not validated by this change. Next: wire live desktop property discovery and request/response handling into a consent-gated backend.

### Linux: report ScreenCast version and cursor capabilities

The read-only probe now requires a valid interface version and reads cursor modes only on version 2 or newer. It reports the available flags and checks the monitor plus hidden cursor combination against the selection validator. A missing property is not treated as an empty advertised mask. The diagnostic does not request permission, start the portal, connect to PipeWire or initiate capture. See the [ScreenCast property definitions](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#properties).

### Linux: isolate ScreenCast request sequencing

The portable Rust gate models the asynchronous [portal request response](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html) and [ScreenCast session lifecycle](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html). It ignores unrelated responses, rejects invalid sequence or payloads, and only releases the next stage after a successful Start response with a nonempty stream list. Cancel and session closure revoke permission to continue. This is protocol logic with offline tests; the future D-Bus adapter must authenticate the portal sender, bind the returned request handle, validate each stream and subscribe to closure. No dialog, session, PipeWire or desktop capture is opened by these tests.

### Linux: bind the ScreenCast gate to D-Bus identity

The gate binds modern Request and Session handles to the calling connection and ignores Response/Closed signals whose bus-assigned sender is not the unique portal owner. The adapter must obtain these names from the same bus, subscribe before calls, correlate returned handles and discard grants after disconnect or an owner change. Legacy handle remapping is not implemented. References: [XDG request handles](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html) and [D-Bus connection names](https://dbus.freedesktop.org/doc/dbus-specification.html#message-protocol-names-bus). This is portable Linux logic; it does not open a live portal, PipeWire, Windows or macOS capture.

### Linux: revoke ScreenCast after the portal loses ownership

The local sequencing gate explicitly invalidates pending requests and granted sessions if the authenticated D-Bus daemon reports a replacement for the bound portal owner, or if the bus disconnects. It cannot be rearmed. The future adapter must authenticate the event headers, confirm ownership before use and stop already-open streams when notified. The gate does not connect to the bus or stop a real stream yet. See the [D-Bus NameOwnerChanged interface](https://dbus.freedesktop.org/doc/dbus-specification.html#bus-messages-name-owner-changed).

### Portable RTMP: keep startup alive on optional legacy command failures

Adapted the behavior of [Midulive RTMP compatibility change](https://github.com/midudev/midulive/commit/5530fcf) to AetherCast's existing reply/status flow. Only the generic NetConnection.Call.Failed error on the two optional legacy transaction IDs is allowed; explicit rejections and mandatory command errors remain fatal. Local TCP loopback verifies the unbroken createStream reply, not a platform broadcast or native Windows/macOS capture.

The client now rejects missing, fractional and out-of-range createStream IDs instead of accidentally publishing to a fallback stream. A TCP loopback peer exercises handshake, connect, rejected optional requests, createStream and success status on the negotiated stream. This does not validate RTMPS certificates or external providers.

### Linux: retain the exact authorized PipeWire nodes

A successful [ScreenCast Start](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html) reports concrete node IDs, not just a count. The local grant now exposes the bound unique sender, session handle, and the original ordered node list. It rejects empty, duplicate, reserved, or excessive lists; 64 streams is the app's guardrail, not a portal limit. PipeWire's [core definitions](https://docs.pipewire.org/core_8h_source.html) reserve the core ID and the wildcard. Revocation removes the view immediately. Local tests exercise the contract only: the adapter still needs real D-Bus message wiring, a matched portal reply FD, and shutdown of existing PipeWire streams on revocation.

### Linux: route portal signals by exact headers

The dependency-free signal dispatcher checks interface and member before routing Request.Response and Session.Closed, and also checks the daemon object path before passing NameOwnerChanged to the sender/name check. The capture adapter must supply bus-authenticated headers and already-deserialized bodies from the same connection, not strings supplied by a capture source. The portable fixture verifies unrelated events do not consume a pending request or revoke a grant; it does not connect to a live session bus or obtain a PipeWire FD. Sources: [D-Bus message header fields](https://dbus.freedesktop.org/doc/dbus-specification.html#message-protocol-header-fields), [portal Request](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html), and [portal Session](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Session.html).

### Linux: correlate the requested ScreenCast session token

The portable gate's constructor now receives the fresh token to send as
`session_handle_token` in CreateSession. It accepts only the exact handle
derived from that token and the caller's bus name; a different handle under
the caller's namespace is not considered this request's session. One Request
path cannot be reused at another stage within the same gate. The future
adapter still owns token generation (including uniqueness across gates),
pre-call subscriptions, real D-Bus I/O, and PipeWire lifetime handling.
[Portal session conventions](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Session.html)
and [ScreenCast CreateSession](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#createsession)
describe the expected path and token. No legacy handle remapping, live desktop
capture, native Windows/macOS tests, or external code imports in this change.

### Linux: preserve stable stream targets on ScreenCast v6+

The gate now takes the version checked on the same bus. Version 1–5 exposes
legacy node IDs. For v6+ the adapter must supply one optional 64-bit serial
property per returned stream, preserving order; an omitted, zero, or repeated
serial rejects the result rather than targeting the legacy node ID. Remote
grants expose a typed choice. [ScreenCast Start](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.ScreenCast.html#start)
documents why IDs can be reused, and [PipeWire target.object](https://docs.pipewire.org/group__pw__keys.html)
documents serial-based targeting. This local validation does not open a socket
or validate hardware. A live adapter still needs to decode the property from
the real reply, open an authorized PipeWire remote and stop on revocation.

### Linux: audit one ScreenCast owner per capability sample

The read-only diagnostic resolves the portal's current unique owner with
[GetNameOwner](https://dbus.freedesktop.org/doc/dbus-specification.html#bus-messages-get-name-owner),
sends all property calls to that owner, and checks the well-known name again
before displaying capabilities. A malformed result or owner mismatch fails the
probe without publishing partially read capabilities. The calls retain
[busctl](https://www.freedesktop.org/software/systemd/man/latest/busctl.html)
non-activation, noninteractive authorization and bounded per-call timeouts.
This is a point-in-time diagnostic, not a capture grant or proof of stable
ownership between separate runs. The actual capture adapter must still bind
its request, session and remote descriptors to one authenticated connection.

### ScreenCast: retiring a cancelled request

The transport can retire only its current request before sending
`Request.Close`. A delayed timer for a completed or different request cannot
revoke an active grant. A late successful response cannot revive a retired
request. The transport must still close known objects on the pinned portal
owner and start a fresh gate for a fresh user-initiated attempt. This is a
portable state-machine change, not desktop capture validation.

Reference: [XDG Desktop Portal Request.Close contract](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Request.html#org-freedesktop-portal-request-close).

### Baseline AVC: reject ambiguous parameter sets

The Windows streaming path emits an avcC containing one SPS and one PPS.
The shared packetizer now rejects distinct parameter sets of the same kind
within a single header or access unit instead of silently choosing the last.
Byte-identical repeats still work. A rejected unit does not change the
active configuration; an unambiguous header can still update it. This
does not claim support for multiple parameter-set IDs. Reference:
[Microsoft H.264 encoder](https://learn.microsoft.com/en-us/windows/win32/medfound/media-foundation-h-264-video-encoder).
