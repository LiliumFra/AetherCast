// SPDX-License-Identifier: GPL-3.0-only
use std::sync::atomic::{AtomicBool, Ordering};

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

#[cfg(test)]
mod tests {
    use super::*;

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
