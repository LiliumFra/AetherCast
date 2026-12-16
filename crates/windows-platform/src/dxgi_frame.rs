// SPDX-License-Identifier: GPL-3.0-only
//! Desktop Duplication image-copy policy; pointer rendering is separate.

// DXGI can wake the duplication session for pointer movement without a new
// desktop surface. Preserve the initial snapshot when the cache is empty.
pub(super) fn copy_desktop_image(cached: bool, present_qpc: i64, mouse_qpc: i64) -> bool {
    !cached || present_qpc != 0 || mouse_qpc == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_only_updates_keep_the_existing_desktop_without_starving_startup() {
        let events = [(0, 10), (0, 11), (20, 21), (0, 22), (30, 0), (0, 0)];
        let mut cached = false;
        let copies = events.map(|(present, pointer)| {
            let copy = copy_desktop_image(cached, present, pointer);
            cached |= copy;
            copy
        });
        assert_eq!(copies, [true, false, true, false, true, true]);
    }
}
