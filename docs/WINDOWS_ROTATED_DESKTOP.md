# Oriented Windows desktop capture

The CPU readback path now applies the output rotation to the active BGRA
pixels before converting them to NV12. The reported width and height follow
the displayed orientation. The upright path still copies active rows
directly; a rotated frame fills the same reusable buffer without allocating a
second image or reading driver row padding.

The explicit GPU NV12 path uses the D3D11 stream rotation capability, with
the source rectangle in native coordinates and the destination rectangle in
display coordinates. Unsupported drivers return an error rather than producing
a sideways frame; the CPU path is available separately, not as an automatic fallback.
Raw BGRA textures stay native. Windows Graphics Capture and cursor composition
are unchanged. Verify both paths and device recovery with a physical monitor,
including a recording after a rotation or display change.

References: [D3D11 stream rotation](https://learn.microsoft.com/en-us/windows/win32/api/d3d11/nf-d3d11-id3d11videocontext-videoprocessorsetstreamrotation),
[Microsoft Desktop Duplication: Rotating the desktop image](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api#rotating-the-desktop-image)
and [the DXGI desktop code in JFEspanolito's Windows port](https://github.com/JFEspanolito/midulive/blob/c2d4ba4e77505cbe1612239d01668fff734bb9b8/crates/platform-windows/src/desktop.rs).
AetherCast uses its own reusable buffer and existing NV12 converter.
