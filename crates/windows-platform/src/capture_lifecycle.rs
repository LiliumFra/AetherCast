// SPDX-License-Identifier: GPL-3.0-only
use std::sync::atomic::{AtomicBool, Ordering};

// WGC and the BGRA consumer share the same allocation ceiling.
pub(super) fn bounded_capture_extent(width: i32, height: i32, max_dimension: u32) -> bool {
    [width, height]
        .into_iter()
        .all(|side| u32::try_from(side).is_ok_and(|side| (1..=max_dimension).contains(&side)))
}

pub(super) fn purge_if_closed<T>(closed: &AtomicBool, cached: &mut Option<T>) -> bool {
    if closed.load(Ordering::Acquire) {
        *cached = None;
        true
    } else {
        false
    }
}

pub(super) fn purge_if_empty_content<T>(width: i32, height: i32, cached: &mut Option<T>) -> bool {
    if width <= 0 || height <= 0 {
        *cached = None;
        true
    } else {
        false
    }
}

// A normal empty poll retains the cached texture; a failed capture does not.
pub(super) fn finish_poll<T, E>(result: Result<bool, E>, cached: &mut Option<T>) -> Result<bool, E> {
    if result.is_err() {
        *cached = None;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_poll_revokes_only_its_cached_texture() {
        let mut selected = Some(42);
        let mut other = Some(84);
        assert_eq!(finish_poll::<_, i32>(Ok(false), &mut selected), Ok(false));
        assert_eq!(selected, Some(42));
        assert_eq!(finish_poll::<_, i32>(Ok(true), &mut other), Ok(true));
        assert_eq!(finish_poll(Err(-7), &mut selected), Err(-7));
        assert_eq!(selected, None);
        assert_eq!(other, Some(84));
        selected = Some(48);
        assert_eq!(finish_poll::<_, i32>(Ok(true), &mut selected), Ok(true));
        assert_eq!(selected, Some(48));
    }

    #[test]
    fn an_empty_content_frame_invalidates_the_previous_texture() {
        let mut cached = Some(42);
        assert!(!purge_if_empty_content(640, 480, &mut cached));
        assert_eq!(cached, Some(42));
        for (width, height) in [(0, 480), (640, 0), (-1, 480), (0, 0)] {
            let mut cached = Some(42);
            assert!(purge_if_empty_content(width, height, &mut cached));
            assert_eq!(cached, None);
            assert!(purge_if_empty_content(width, height, &mut cached));
        }
    }

    #[test]
    fn closing_the_source_discards_only_the_cached_frame() {
        let a_closed = AtomicBool::new(false);
        let b_closed = AtomicBool::new(false);
        let mut a = Some(91);
        let mut b = Some(23);
        assert!(!purge_if_closed(&a_closed, &mut a));
        assert_eq!(a, Some(91));

        a_closed.store(true, Ordering::Release);
        assert!(purge_if_closed(&a_closed, &mut a));
        assert_eq!(a, None);
        assert!(purge_if_closed(&a_closed, &mut a));
        assert!(!purge_if_closed(&b_closed, &mut b));
        assert_eq!(b, Some(23));
    }
}

#[cfg(test)]
mod pool_extent_tests {
    use super::bounded_capture_extent;

    #[test]
    fn accepts_supported_dimensions_and_rejects_oversized_resizes() {
        for (w, h, limit, ok) in [
            (1920, 1080, 16_384, true),
            (16_384, 16_384, 16_384, true),
            (16_385, 1080, 16_384, false),
            (1080, 16_385, 16_384, false),
            (1920, 0, 16_384, false),
            (-1, 1080, 16_384, false),
            (i32::MAX, i32::MAX, 16_384, false),
        ] {
            assert_eq!(bounded_capture_extent(w, h, limit), ok);
        }
    }
}
