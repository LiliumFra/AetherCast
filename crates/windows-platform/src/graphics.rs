// SPDX-License-Identifier: GPL-3.0-only
//! Owned D3D11 resources and monitor capture. Immediate contexts remain private.

#[path = "desktop_rotation.rs"]
mod desktop_rotation;
use desktop_rotation::{Orientation, PackedRows};

#[path = "dxgi_frame.rs"]
mod dxgi_frame;
use crate::{describe, enumerate};
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_NOT_FOUND, IDXGIAdapter};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
};

pub(crate) const MAX_BGRA_DIMENSION: u32 = 16_384;

/// A real Direct3D device. WARP is selected explicitly and never described as
/// hardware acceleration. COM references release resources automatically.
pub struct GraphicsDevice {
    pub(crate) device: ID3D11Device,
    level: D3D_FEATURE_LEVEL,
    adapter_luid: Option<u64>,
}

/// Owned single-sample BGRA texture in device-local/default memory.
/// Contents are unspecified until written by capture or rendering.
pub struct BgraTexture {
    pub(crate) texture: ID3D11Texture2D,
}

impl GraphicsDevice {
    /// Open precisely the requested adapter; a stale LUID is an error.
    pub fn open(luid: u64) -> Result<Self> {
        Self::open_inner(luid,false)
    }

    /// Require video interfaces on the selected adapter for the MF/D3D path.
    pub fn open_video(luid:u64)->Result<Self>{Self::open_inner(luid,true)}

    fn open_inner(luid:u64,video:bool)->Result<Self>{
        for adapter in enumerate()? {
            if describe(&adapter)?.luid == luid {
                let base: &IDXGIAdapter = &adapter;
                return Self::create(Some(base), D3D_DRIVER_TYPE_UNKNOWN, Some(luid),video);
            }
        }
        Err(Error::from_hresult(DXGI_ERROR_NOT_FOUND))
    }

    /// Explicit software device for tests and diagnostics on headless machines.
    pub fn warp() -> Result<Self> {
        Self::create(None, D3D_DRIVER_TYPE_WARP, None,false)
    }

    fn create(adapter: Option<&IDXGIAdapter>, driver: D3D_DRIVER_TYPE, luid: Option<u64>,video:bool) -> Result<Self> {
        let mut device = None;
        let mut level = D3D_FEATURE_LEVEL::default();
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let flags=if video{D3D11_CREATE_DEVICE_BGRA_SUPPORT|D3D11_CREATE_DEVICE_VIDEO_SUPPORT}else{D3D11_CREATE_DEVICE_BGRA_SUPPORT};
        // SAFETY: adapter is owned by the caller for the duration of this call;
        // UNKNOWN is paired with an adapter, WARP with none. Outputs and feature
        // level slice are initialized, valid, and live throughout the call.
        unsafe {
            D3D11CreateDevice(
                adapter,
                driver,
                Default::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                None,
            )?;
        }
        Ok(Self { device: device.ok_or_else(|| Error::from_hresult(E_POINTER))?, level, adapter_luid: luid })
    }

    pub fn feature_level(&self) -> u32 {
        self.level.0 as u32
    }

    pub fn adapter_luid(&self) -> Option<u64> {
        self.adapter_luid
    }

    /// Allocate a texture usable as both a render target and shader input.
    /// Zero and out-of-range dimensions are rejected before calling the driver.
    /// No CPU mapping or inter-device sharing is requested.
    pub fn create_bgra_texture(&self, width: u32, height: u32) -> Result<BgraTexture> {
        if width == 0 || height == 0 || width > MAX_BGRA_DIMENSION || height > MAX_BGRA_DIMENSION {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: descriptor is valid and live; initial data may be null for
        // DEFAULT resources. COM writes an owned interface to the output slot.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
        Ok(BgraTexture { texture: texture.ok_or_else(|| Error::from_hresult(E_POINTER))? })
    }
}

impl BgraTexture {
    /// Query the actual native resource dimensions rather than cached inputs.
    pub fn dimensions(&self) -> (u32, u32) {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: live owned resource and writable initialized descriptor.
        unsafe { self.texture.GetDesc(&mut desc) };
        (desc.Width, desc.Height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warp_allocates_real_textures_and_rejects_invalid_dimensions() {
        let device = GraphicsDevice::warp().expect("D3D11 WARP unavailable");
        assert_eq!(device.adapter_luid(), None);
        assert!(device.feature_level() >= D3D_FEATURE_LEVEL_11_0.0 as u32);
        let texture = device.create_bgra_texture(64, 48).expect("allocate BGRA texture");
        assert_eq!(texture.dimensions(), (64, 48));
        for (w, h) in [(0, 48), (64, 0), (16_385, 48)] {
            assert_eq!(device.create_bgra_texture(w, h).err().unwrap().code(), E_INVALIDARG);
        }
    }
}

/// Live display metadata. The adapter LUID and output index are session-local;
/// enumerate again after a display configuration change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayInfo {
    pub adapter_luid: u64,
    pub output_index: u32,
    pub name: String,
    pub desktop_bounds: (i32, i32, i32, i32),
    pub rotation: i32,
}

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIOutput1,
    IDXGIOutputDuplication, IDXGIResource,
};

/// Enumerate only outputs attached to the current desktop.
pub fn displays() -> Result<Vec<DisplayInfo>> {
    let mut displays = Vec::new();
    for adapter in enumerate()? {
        let luid = describe(&adapter)?.luid;
        for index in 0..u32::MAX {
            // SAFETY: the adapter is alive; the index is a value, not a pointer.
            let output = match unsafe { adapter.EnumOutputs(index) } {
                Ok(output) => output,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e),
            };
            // SAFETY: the live output returns a descriptor by value.
            let desc = unsafe { output.GetDesc()? };
            if !desc.AttachedToDesktop.as_bool() {
                continue;
            }
            let len = desc.DeviceName.iter().position(|&c| c == 0).unwrap_or(desc.DeviceName.len());
            let rect = desc.DesktopCoordinates;
            displays.push(DisplayInfo {
                adapter_luid: luid,
                output_index: index,
                name: String::from_utf16_lossy(&desc.DeviceName[..len]),
                desktop_bounds: (rect.left, rect.top, rect.right, rect.bottom),
                rotation: desc.Rotation.0,
            });
        }
    }
    Ok(displays)
}

/// Acquired frame lifetime guard. Releases the DXGI-owned frame even if
/// resource conversion, allocation, or validation returns an error.
struct Acquired<'a> {
    duplication: &'a IDXGIOutputDuplication,
    active: bool,
}

impl Acquired<'_> {
    fn release(mut self) -> Result<()> {
        self.active = false;
        // SAFETY: AcquireNextFrame succeeded; this is its single release.
        unsafe { self.duplication.ReleaseFrame() }
    }
}

impl Drop for Acquired<'_> {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: the guard exists only following a successful acquisition.
            let _ = unsafe { self.duplication.ReleaseFrame() };
        }
    }
}

/// Full-monitor Desktop Duplication session. The immediate context is private
/// and all frame operations require exclusive access. A cached GPU texture
/// is overwritten on the next successful capture; callers borrow it.
pub struct DesktopCapture {
    duplication: IDXGIOutputDuplication,
    context: ID3D11DeviceContext,
    graphics: GraphicsDevice,
    cached: Option<BgraTexture>,
    staging: Option<ID3D11Texture2D>,
    readback_bgra: Vec<u8>,
    readback_orientation: Orientation,
    // Keep the session and context confined to their creation thread.
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

pub struct DesktopFrame<'a> {
    pub texture: &'a BgraTexture,
    /// Number of desktop updates accumulated by DXGI.
    pub accumulated_frames: u32,
    /// Native QPC ticks; not a nanosecond timestamp.
    pub present_qpc: i64,
    /// DXGI has already blacked out protected pixels in this image.
    pub protected_content_masked: bool,
}

impl DesktopCapture {
    /// Start capture only for an explicitly selected, still-present display.
    /// Native BGRA textures use DXGI orientation. The CPU and supported GPU
    /// NV12 paths apply the output rotation; pointer shapes are not composited.
    pub fn open(selected: &DisplayInfo) -> Result<Self> {Self::open_inner(selected,false)}

    /// Explicit video-capable device for GPU conversion.
    pub fn open_video(selected:&DisplayInfo)->Result<Self>{Self::open_inner(selected,true)}

    fn open_inner(selected:&DisplayInfo,video:bool)->Result<Self>{
        for adapter in enumerate()? {
            if describe(&adapter)?.luid != selected.adapter_luid {
                continue;
            }
            // SAFETY: live adapter, value index. Stale indexes return an error.
            let output = unsafe { adapter.EnumOutputs(selected.output_index)? };
            // SAFETY: live output and value result.
            let desc = unsafe { output.GetDesc()? };
            let len = desc.DeviceName.iter().position(|&c| c == 0).unwrap_or(desc.DeviceName.len());
            if !desc.AttachedToDesktop.as_bool()
                || String::from_utf16_lossy(&desc.DeviceName[..len]) != selected.name {
                return Err(Error::from_hresult(DXGI_ERROR_NOT_FOUND));
            }
            let readback_orientation = match desc.Rotation {
                DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED => Orientation::Upright,
                DXGI_MODE_ROTATION_ROTATE90 => Orientation::Right,
                DXGI_MODE_ROTATION_ROTATE180 => Orientation::Inverted,
                DXGI_MODE_ROTATION_ROTATE270 => Orientation::Left,
                _ => return Err(Error::from_hresult(E_INVALIDARG)),
            };
            let output: IDXGIOutput1 = output.cast()?;
            let graphics = GraphicsDevice::create(
                Some(&adapter), D3D_DRIVER_TYPE_UNKNOWN, Some(selected.adapter_luid),video
            )?;
            // SAFETY: the D3D device was created on the exact output adapter.
            let duplication = unsafe { output.DuplicateOutput(&graphics.device)? };
            // SAFETY: owned live device; no external context access.
            let context = unsafe { graphics.device.GetImmediateContext()? };
            return Ok(Self { duplication, context, graphics, cached: None, staging: None, readback_bgra: Vec::new(), readback_orientation, _thread: Default::default() });
        }
        Err(Error::from_hresult(DXGI_ERROR_NOT_FOUND))
    }

    /// Wait for a desktop update, up to a bounded timeout. None means timeout
    /// or a pointer-only event after the first snapshot, not failure. Access-loss and other native errors propagate; the owner
    /// must re-enumerate and recreate the session after display changes.
    /// The full BGRA texture is copied on GPU; no CPU mapping occurs.
    pub fn next_frame(&mut self, timeout_ms: u32) -> Result<Option<DesktopFrame<'_>>> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: both initialized output slots are writable. Exclusive self
        // ensures no concurrent acquisition on this duplication object.
        match unsafe { self.duplication.AcquireNextFrame(timeout_ms.min(1000), &mut info, &mut resource) } {
            Ok(()) => {},
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(e) => return Err(e),
        }
        let acquired = Acquired { duplication: &self.duplication, active: true };
        if !dxgi_frame::copy_desktop_image(
            self.cached.is_some(), info.LastPresentTime, info.LastMouseUpdateTime,
        ) {
            // Pointer composition is not implemented here. Release the native
            // frame without copying or presenting a duplicate desktop image.
            acquired.release()?;
            return Ok(None);
        }
        let source: ID3D11Texture2D = resource.ok_or_else(|| Error::from_hresult(E_POINTER))?.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: live acquired texture, valid descriptor output.
        unsafe { source.GetDesc(&mut desc) };
        if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.SampleDesc.Count != 1
            || desc.SampleDesc.Quality != 0 || desc.MipLevels != 1 || desc.ArraySize != 1 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        if self.cached.as_ref().is_none_or(|texture| texture.dimensions() != (desc.Width, desc.Height)) {
            self.cached = Some(self.graphics.create_bgra_texture(desc.Width, desc.Height)?);
        }
        let target = self.cached.as_ref().ok_or_else(|| Error::from_hresult(E_POINTER))?;
        // SAFETY: both resources belong to this device; dimensions, format,
        // sample count, array size and mip count match. Context is thread-confined.
        unsafe { self.context.CopyResource(&target.texture, &source) };
        // SAFETY: a live device reports its removal status.
        unsafe { self.graphics.device.GetDeviceRemovedReason()? };
        acquired.release()?;
        Ok(Some(DesktopFrame {
            texture: target,
            accumulated_frames: info.AccumulatedFrames,
            present_qpc: info.LastPresentTime,
            protected_content_masked: info.ProtectedContentMaskedOut.as_bool(),
        }))
    }
}

/// Map guard pairs every successful Map with Unmap, including error paths.
struct ReadMap<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}
impl Drop for ReadMap<'_> {
    fn drop(&mut self) {
        // SAFETY: this guard represents one successful subresource-0 Map;
        // context and staging texture are live and confined to this thread.
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

impl DesktopCapture {
    /// CPU fallback for the MP4 writer. Read the latest frame into reusable
    /// NV12 storage. This is intentionally NOT a zero-copy or HDR path.
    /// Call only after a successful capture. No raw mapped pointer escapes.
    pub fn latest_gpu_nv12(&mut self) -> Result<crate::gpu_video::Nv12Surface> {
        let source=self.cached.as_ref().ok_or_else(|| Error::from_hresult(E_POINTER))?;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_VIDEO_PROCESSOR_ROTATION_90, D3D11_VIDEO_PROCESSOR_ROTATION_180,
            D3D11_VIDEO_PROCESSOR_ROTATION_270,
        };
        let (width, height) = source.dimensions();
        let rotation = match self.readback_orientation {
            Orientation::Upright => return crate::gpu_video::convert(&self.graphics.device, &self.context, source),
            Orientation::Right => D3D11_VIDEO_PROCESSOR_ROTATION_90,
            Orientation::Inverted => D3D11_VIDEO_PROCESSOR_ROTATION_180,
            Orientation::Left => D3D11_VIDEO_PROCESSOR_ROTATION_270,
        };
        let (out_w, out_h) = PackedRows::new(width as usize, height as usize, self.readback_orientation)
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?.dimensions();
        crate::gpu_video::convert_rotated(
            &self.graphics.device, &self.context, source, out_w as u32, out_h as u32, Some(rotation),
        )
    }

    pub fn read_latest_nv12(&mut self, output: &mut Vec<u8>) -> Result<(u32,u32)> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
        };
        let source = self.cached.as_ref().ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let (width,height) = source.dimensions();
        let layout = PackedRows::new(width as usize, height as usize, self.readback_orientation)
            .filter(|_| width >= 16 && height >= 16)
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let recreate = self.staging.as_ref().is_none_or(|texture| {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: the texture is owned and desc is writable.
            unsafe { texture.GetDesc(&mut desc) };
            (desc.Width,desc.Height) != (width,height)
        });
        if recreate {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width, Height: height, MipLevels: 1, ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0, CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32, MiscFlags: 0,
            };
            let mut texture = None;
            // SAFETY: valid staging descriptor, output slot and same live device.
            unsafe { self.graphics.device.CreateTexture2D(&desc, None, Some(&mut texture))? };
            self.staging = Some(texture.ok_or_else(|| Error::from_hresult(E_POINTER))?);
        }
        let staging = self.staging.as_ref().ok_or_else(|| Error::from_hresult(E_POINTER))?;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: same device and matching compatible formats, no active map;
        // Map synchronizes the readback and writes a valid descriptor.
        unsafe {
            self.context.CopyResource(staging, &source.texture);
            self.graphics.device.GetDeviceRemovedReason()?;
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let _map = ReadMap { context: &self.context, texture: staging };
        let (w,h,stride) = (width as usize,height as usize,mapped.RowPitch as usize);
        let row = w * 4;
        let len = stride.checked_mul(h-1).and_then(|n|n.checked_add(row))
            .filter(|n| *n <= isize::MAX as usize)
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        if mapped.pData.is_null() || stride < row { return Err(Error::from_hresult(E_POINTER)); }
        // Read initialized pixel bytes only. Driver row padding may be
        // uninitialized and must never be exposed as a Rust &[u8].
        self.readback_bgra.resize(row*h,0);
        for y in 0..h {
            let offset = y*stride;
            debug_assert!(offset+row <= len);
            // SAFETY: mapped BGRA subresource remains live through _map;
            // checked RowPitch arithmetic bounds the active pixel bytes.
            let pixels = unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(offset),row)
            };
            layout.write_row(y, pixels, &mut self.readback_bgra);
        }
        let (out_w, out_h) = layout.dimensions();
        output.resize(out_w * out_h * 3 / 2, 0);
        crate::pixel_conversion::bgra_to_nv12(out_w, out_h, out_w * 4, &self.readback_bgra, output)
            .map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        Ok((out_w as u32, out_h as u32))
    }
}
