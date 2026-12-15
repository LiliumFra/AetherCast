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

#[cfg(test)]
mod tests {
    use super::*;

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
