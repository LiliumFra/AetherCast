// SPDX-License-Identifier: GPL-3.0-only
// Based on Midulive by midudev (https://github.com/midudev/midulive).
// See LICENSE and NOTICE.md.

//! Platform-independent monotonic video clock.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Shared presentation grid. Derive each boundary from the origin so that
/// 60 frames span exactly one second, even during long streams.
pub fn video_ticks(at: Instant, fps: u32) -> (u64, Instant, Instant) {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ticks_from(*ORIGIN.get_or_init(|| at), at, fps)
}

fn ticks_from(origin: Instant, at: Instant, fps: u32) -> (u64, Instant, Instant) {
    let fps = u128::from(fps.max(1));
    let index = at.saturating_duration_since(origin).as_nanos() * fps / 1_000_000_000;
    let boundary = |i: u128| {
        origin + Duration::from_nanos((i * 1_000_000_000).div_ceil(fps) as u64)
    };
    (index as u64, boundary(index), boundary(index + 1))
}

/// Monotonic elapsed time in nanoseconds.
pub fn now_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_boundaries_remain_exact_after_long_streams() {
        let origin = Instant::now();
        for fps in [24, 25, 30, 50, 60, 120] {
            for seconds in [0, 1, 3600, 86_400] {
                let at = origin + Duration::from_secs(seconds);
                let (index, start, end) = ticks_from(origin, at, fps);
                assert_eq!(index, seconds * u64::from(fps));
                assert_eq!(start, at);
                assert!(end > start);
                let (next, next_start, _) = ticks_from(origin, end, fps);
                assert_eq!(next, index + 1);
                assert_eq!(next_start, end);
            }
        }
    }

    #[test]
    fn fractional_frame_boundary_and_zero_rate_are_safe() {
        let origin = Instant::now();
        let at = origin + Duration::from_nanos(16_666_666);
        let (index, _, end) = ticks_from(origin, at, 60);
        assert_eq!(index, 0);
        assert_eq!(end, origin + Duration::from_nanos(16_666_667));
        let (index, start, end) = ticks_from(origin, origin, 0);
        assert_eq!(index, 0);
        assert_eq!(start, origin);
        assert_eq!(end, origin + Duration::from_secs(1));
    }
}
