# Oriented Windows desktop capture

The CPU readback path now applies the output rotation to the active BGRA
pixels before converting them to NV12. The reported width and height follow
the displayed orientation. The upright path still copies active rows
directly; a rotated frame fills the same reusable buffer without allocating a
second image or reading driver row padding.

This does not rotate the raw GPU surface used by native hardware conversion,
add rotation to Windows Graphics Capture, or draw a cursor. Windows device
recovery still requires the caller to recreate the DXGI session after access
loss. Verify these cases with a physically rotated monitor, including a
recording after a rotation or display change.

References: [Microsoft Desktop Duplication: Rotating the desktop image](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api#rotating-the-desktop-image)
and [the DXGI desktop code in JFEspanolito's Windows port](https://github.com/JFEspanolito/midulive/blob/c2d4ba4e77505cbe1612239d01668fff734bb9b8/crates/platform-windows/src/desktop.rs).
AetherCast uses its own reusable buffer and existing NV12 converter.
