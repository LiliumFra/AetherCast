# AetherCast identity

**Name:** AetherCast. **Tagline:** One studio. Every platform.

The logo is an angular A crossed by a cut-out amber signal beam. Its shape identifies
the app without a wordmark, and the amber stroke remains visible at small sizes.

| Token | Value | Use |
| --- | --- | --- |
| Studio black | `#101B25` | Documentation banner |
| Slate | `#111D28` | Mark background |
| Signal mint | `#82F4CE` | Primary mark and accent |
| Beam amber | `#FFC280` | Signal beam |
| Frost | `#F3F8FA` | Wordmark on dark surfaces |

- [App mark](../resources/brand/aethercast-mark.svg): canonical scaling source.
- [Repository banner](../resources/brand/aethercast-banner.svg): documentation only.
- Export the mark from the original SVG, not from the banner. Keep the tile,
  proportions, and amber beam; do not add text to taskbar-size variants.
- [Windows ICO](../resources/brand/aethercast.ico) contains 16–256 px sizes;
  [Linux PNG](../resources/brand/aethercast-256.png) is 256 px. [macOS ICNS](../resources/AppIcon.icns)
  replaces the bundled fork icon. Generate the three from the same SVG with
  `python3 scripts/make-icon.py` (Inkscape and Pillow).
- A file-format inspection is not a native launch check. The Windows and Linux
  packaging still need to adopt their assets and pass taskbar/launcher testing.
  Native distribution also needs an independent application identifier/signing identity.

AetherCast is independent. Do not reuse Midulive’s visual identity or imply
endorsement. The original software attribution and legal notices remain intact.
