// SPDX-License-Identifier: GPL-3.0-only
//! Owned D3D11 devices and textures. The device context is not exposed yet:
//! later capture and compositing must define their synchronization contract.

use crate::{describe, enumerate};
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_NOT_FOUND, IDXGIAdapter};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};

/// A real Direct3D device. WARP is selected explicitly and never described as
/// hardware acceleration. COM references release resources automatically.
pub struct GraphicsDevice {
    device: ID3D11Device,
    level: D3D_FEATURE_LEVEL,
    adapter_luid: Option<u64>,
}

/// Owned single-sample BGRA texture in device-local/default memory.
/// Contents are unspecified until written by capture or rendering.
pub struct BgraTexture {
    texture: ID3D11Texture2D,
}

impl GraphicsDevice {
    /// Open precisely the requested adapter; a stale LUID is an error.
    pub fn open(luid: u64) -> Result<Self> {
        for adapter in enumerate()? {
            if describe(&adapter)?.luid == luid {
                let base: &IDXGIAdapter = (&adapter).into();
                return Self::create(Some(base), D3D_DRIVER_TYPE_UNKNOWN, Some(luid));
            }
        }
        Err(Error::from_hresult(DXGI_ERROR_NOT_FOUND))
    }

    /// Explicit software device for tests and diagnostics on headless machines.
    pub fn warp() -> Result<Self> {
        Self::create(None, D3D_DRIVER_TYPE_WARP, None)
    }

    fn create(adapter: Option<&IDXGIAdapter>, driver: D3D_DRIVER_TYPE, luid: Option<u64>) -> Result<Self> {
        let mut device = None;
        let mut level = D3D_FEATURE_LEVEL::default();
        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        // SAFETY: adapter is owned by the caller for the duration of this call;
        // UNKNOWN is paired with an adapter, WARP with none. Outputs and feature
        // level slice are initialized, valid, and live throughout the call.
        unsafe {
            D3D11CreateDevice(
                adapter,
                driver,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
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
        const MAX_DIMENSION: u32 = 16_384;
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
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
