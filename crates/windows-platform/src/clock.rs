// SPDX-License-Identifier: GPL-3.0-only
//! Shared QPC time domain for DXGI video and WASAPI audio.
use windows::core::{Error, Result};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

#[derive(Clone, Copy, Debug)]
pub struct QpcClock {
    frequency: u64,
}
impl QpcClock {
    pub fn new() -> Result<Self> {
        let mut frequency = 0i64;
        // SAFETY: writable i64 output valid for the duration of the call.
        unsafe { QueryPerformanceFrequency(&mut frequency)? };
        if frequency <= 0 { return Err(Error::from_hresult(E_INVALIDARG)); }
        Ok(Self { frequency: frequency as u64 })
    }

    /// Convert DXGI LastPresentTime to the same 100 ns QPC units as WASAPI.
    /// A zero DXGI timestamp denotes no new desktop image; return None.
    pub fn video_100ns(&self, ticks: i64) -> Option<u64> {
        if ticks <= 0 { return None; }
        u64::try_from((ticks as u128) * 10_000_000 / u128::from(self.frequency)).ok()
    }

    pub fn now_100ns(&self) -> Result<u64> {
        let mut ticks = 0i64;
        // SAFETY: writable i64 output valid for the call.
        unsafe { QueryPerformanceCounter(&mut ticks)? };
        self.video_100ns(ticks).ok_or_else(|| Error::from_hresult(E_INVALIDARG))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conversion_preserves_shared_clock_units() {
        let clock = QpcClock { frequency: 3_000_000 };
        assert_eq!(clock.video_100ns(3_000_000), Some(10_000_000));
        assert_eq!(clock.video_100ns(3), Some(10));
        assert_eq!(clock.video_100ns(0), None);
        assert_eq!(clock.video_100ns(-1), None);
        assert_eq!(clock.video_100ns(259_200_000_000), Some(864_000_000_000));
        let live = QpcClock::new().unwrap();
        let start = live.now_100ns().unwrap();
        assert!(live.now_100ns().unwrap() >= start);
    }
}
