// SPDX-License-Identifier: GPL-3.0-only
//! Timestamp mapping for decoded file frames on a constant-rate output grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClockError {
    Rate,
    Regression,
    Overflow,
}
pub struct PlaybackClock {
    numerator: u32,
    denominator: u32,
    origin: Option<i64>,
    last: Option<i64>,
}
impl PlaybackClock {
    pub fn new(fps: u32) -> Result<Self, ClockError> {
        Self::new_ratio(fps, 1)
    }

    /// Build a constant-rate grid without rounding fractional source rates.
    /// As for whole rates, supported frame rates are 1 through 120 fps.
    pub fn new_ratio(numerator: u32, denominator: u32) -> Result<Self, ClockError> {
        if denominator == 0
            || numerator < denominator
            || u64::from(numerator) > 120 * u64::from(denominator)
        {
            return Err(ClockError::Rate);
        }
        Ok(Self {
            numerator,
            denominator,
            origin: None,
            last: None,
        })
    }
    /// Earliest output tick at or after the decoded presentation time.
    /// Equal timestamps are valid; decreasing timestamps are rejected.
    pub fn frame_tick(&mut self, pts: i64) -> Result<u64, ClockError> {
        if self.last.is_some_and(|last| pts < last) {
            return Err(ClockError::Regression);
        }
        let origin = self.origin.unwrap_or(pts);
        let delta = (i128::from(pts) - i128::from(origin)) as u128;
        let tick = delta
            .checked_mul(u128::from(self.numerator))
            .ok_or(ClockError::Overflow)?
            .div_ceil(10_000_000 * u128::from(self.denominator));
        let tick = u64::try_from(tick).map_err(|_| ClockError::Overflow)?;
        self.origin = Some(origin);
        self.last = Some(pts);
        Ok(tick)
    }
    pub fn tick_ns(&self, tick: u64) -> Result<u64, ClockError> {
        u64::try_from(
            u128::from(tick) * 1_000_000_000 * u128::from(self.denominator)
                / u128::from(self.numerator),
        )
        .map_err(|_| ClockError::Overflow)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offset_fractional_frames_and_long_duration() {
        let mut clock = PlaybackClock::new(30).unwrap();
        assert_eq!(clock.frame_tick(-100), Ok(0));
        assert_eq!(clock.frame_tick(333_233), Ok(1));
        assert_eq!(clock.frame_tick(333_234), Ok(2));
        assert_eq!(clock.frame_tick(333_234), Ok(2));
        assert_eq!(clock.frame_tick(333_233), Err(ClockError::Regression));
        assert_eq!(clock.frame_tick(863_999_999_900), Ok(2_592_000));
        assert_eq!(clock.tick_ns(2_592_000), Ok(86_400_000_000_000));
        assert!(PlaybackClock::new(0).is_err());
    }
}

#[cfg(test)]
mod rational_tests {
    use super::*;

    #[test]
    fn preserves_ntsc_cycle_boundaries_and_negative_source_origins() {
        for (num, den) in [(24_000, 1001), (30_000, 1001), (60_000, 1001)] {
            let mut clock = PlaybackClock::new_ratio(num, den).unwrap();
            let origin = -1_234;
            let cycle_100ns = 10_000_000 * i64::from(den);
            assert_eq!(clock.frame_tick(origin), Ok(0));
            assert_eq!(clock.frame_tick(origin + cycle_100ns), Ok(u64::from(num)));
            assert_eq!(
                clock.frame_tick(origin + cycle_100ns + 1),
                Ok(u64::from(num) + 1)
            );
            assert_eq!(
                clock.frame_tick(origin + cycle_100ns),
                Err(ClockError::Regression)
            );
            let at = u64::from(num) * 48;
            assert_eq!(clock.frame_tick(origin + cycle_100ns * 48), Ok(at));
            assert_eq!(clock.tick_ns(at), Ok(u64::from(den) * 48_000_000_000));
        }
        assert_eq!(
            PlaybackClock::new_ratio(0, 1001).err(),
            Some(ClockError::Rate)
        );
        assert_eq!(
            PlaybackClock::new_ratio(30_000, 0).err(),
            Some(ClockError::Rate)
        );
        assert_eq!(PlaybackClock::new_ratio(1, 2).err(), Some(ClockError::Rate));
        assert_eq!(
            PlaybackClock::new_ratio(u32::MAX, 1).err(),
            Some(ClockError::Rate)
        );
        assert_eq!(
            PlaybackClock::new_ratio(30_000, 1001)
                .unwrap()
                .tick_ns(u64::MAX),
            Err(ClockError::Overflow)
        );
    }

    #[test]
    fn equivalent_rates_match_legacy_integer_configuration() {
        for fps in [1, 24, 30, 60, 120] {
            let mut old = PlaybackClock::new(fps).unwrap();
            let mut ratio = PlaybackClock::new_ratio(fps * 1001, 1001).unwrap();
            for p in [-555_000_i64, -1, 0, 33_333, 5_000_001, 3_600_000_000_000] {
                let a = old.frame_tick(p);
                assert_eq!(a, ratio.frame_tick(p));
                assert_eq!(old.tick_ns(a.unwrap()), ratio.tick_ns(a.unwrap()));
            }
        }
    }
}
