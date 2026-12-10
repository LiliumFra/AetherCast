// SPDX-License-Identifier: GPL-3.0-only
//! Windows-native backend boundary. No Apple frameworks or simulated devices.
#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

pub mod aac;
pub mod audio;
pub mod overlay;
pub mod clock;
pub mod codec_probe;
pub mod windows_list;
pub mod window_capture;
pub mod gpu_video;
pub mod hardware_encoder;
pub mod video_source;
pub mod live_mix;
pub mod reconnect;
pub mod graphics;
pub mod recording;
pub mod studio_record;
pub mod encoder;
pub mod stream;
#[path = "../../../src/avc.rs"]
pub mod avc;
#[path = "../../../src/pixel_conversion.rs"]
mod pixel_conversion;
pub use graphics::{BgraTexture, GraphicsDevice};

use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
    IDXGIAdapter1, IDXGIFactory1,
};

/// A snapshot of an actual DXGI adapter. A LUID is local to the running system,
/// not a persistent identifier across reboots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInfo {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub luid: u64,
    pub dedicated_video_bytes: u64,
    pub shared_system_bytes: u64,
    pub software: bool,
}

#[derive(Debug)]
pub struct AdapterProbe {
    pub info: AdapterInfo,
    /// The reported D3D11 feature level, not proof of hardware encoding.
    pub feature_level: Result<u32, windows::core::Error>,
}

fn enumerate() -> windows::core::Result<Vec<IDXGIAdapter1>> {
    // SAFETY: DXGI creates an owned, typed COM interface; there are no raw inputs.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut adapters = Vec::new();
    for index in 0..u32::MAX {
        // SAFETY: the live factory owns the enumeration; any index is valid to query.
        match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapters.push(adapter),
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => return Ok(adapters),
            Err(e) => return Err(e),
        }
    }
    Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))
}

fn describe(adapter: &IDXGIAdapter1) -> windows::core::Result<AdapterInfo> {
    // SAFETY: the adapter is a live owned COM interface; GetDesc1 returns a value.
    let desc = unsafe { adapter.GetDesc1()? };
    let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
    Ok(AdapterInfo {
        name: String::from_utf16_lossy(&desc.Description[..len]),
        vendor_id: desc.VendorId,
        device_id: desc.DeviceId,
        luid: (u64::from(desc.AdapterLuid.HighPart as u32) << 32) | u64::from(desc.AdapterLuid.LowPart),
        dedicated_video_bytes: desc.DedicatedVideoMemory as u64,
        shared_system_bytes: desc.SharedSystemMemory as u64,
        software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
    })
}

/// Enumerate actual adapters without allocating rendering devices.
pub fn adapters() -> windows::core::Result<Vec<AdapterInfo>> {
    enumerate()?.iter().map(describe).collect()
}

/// Probe D3D11 availability on every adapter. A failed probe is retained rather
/// than silently substituting a different GPU or claiming hardware support.
pub fn probe_adapters() -> windows::core::Result<Vec<AdapterProbe>> {
    enumerate()?.iter().map(|adapter| {
        let info = describe(adapter)?;
        let mut level = D3D_FEATURE_LEVEL::default();
        // SAFETY: the adapter is live, UNKNOWN is required for an explicit adapter,
        // the output pointer is valid for the call, and unused outputs are null.
        let result = unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                None,
                Some(&mut level),
                None,
            )
        };
        Ok(AdapterProbe { info, feature_level: result.map(|()| level.0 as u32) })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxgi_enumerates_real_adapters() {
        let list = adapters().expect("DXGI enumeration failed");
        for (index, adapter) in list.iter().enumerate() {
            assert!(!adapter.name.trim().is_empty());
            assert!(!list[..index].iter().any(|previous| previous.luid == adapter.luid));
        }
    }
}
