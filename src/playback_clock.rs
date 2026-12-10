// SPDX-License-Identifier: GPL-3.0-only
//! Timestamp mapping for decoded file frames on a constant-rate output grid.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ClockError { Rate, Regression, Overflow }
pub struct PlaybackClock { fps:u32, origin:Option<i64>, last:Option<i64> }
impl PlaybackClock {
    pub fn new(fps:u32)->Result<Self,ClockError>{
        if !(1..=120).contains(&fps){return Err(ClockError::Rate)}
        Ok(Self{fps,origin:None,last:None})
    }
    /// Earliest output tick at or after the decoded presentation time.
    /// Equal timestamps are valid; decreasing timestamps are rejected.
    pub fn frame_tick(&mut self,pts:i64)->Result<u64,ClockError>{
        if self.last.is_some_and(|last|pts<last){return Err(ClockError::Regression)}
        let origin=self.origin.unwrap_or(pts);
        let delta=(i128::from(pts)-i128::from(origin)) as u128;
        let tick=delta.checked_mul(u128::from(self.fps)).ok_or(ClockError::Overflow)?
            .div_ceil(10_000_000);
        let tick=u64::try_from(tick).map_err(|_|ClockError::Overflow)?;
        self.origin=Some(origin);self.last=Some(pts);Ok(tick)
    }
    pub fn tick_ns(&self,tick:u64)->Result<u64,ClockError>{
        u64::try_from(u128::from(tick)*1_000_000_000/u128::from(self.fps)).map_err(|_|ClockError::Overflow)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn offset_fractional_frames_and_long_duration(){
        let mut clock=PlaybackClock::new(30).unwrap();
        assert_eq!(clock.frame_tick(-100),Ok(0));
        assert_eq!(clock.frame_tick(333_233),Ok(1));
        assert_eq!(clock.frame_tick(333_234),Ok(2));
        assert_eq!(clock.frame_tick(333_234),Ok(2));
        assert_eq!(clock.frame_tick(333_233),Err(ClockError::Regression));
        assert_eq!(clock.frame_tick(863_999_999_900),Ok(2_592_000));
        assert_eq!(clock.tick_ns(2_592_000),Ok(86_400_000_000_000));
        assert!(PlaybackClock::new(0).is_err());
    }
}
