// SPDX-License-Identifier: GPL-3.0-only
/// The synchronous reader can deliver a final sample with EOF. A fatal flag
/// instead prevents all future reader method calls, even after polling again.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ReaderState {
    #[default]
    Ready,
    Ended,
    Failed,
}

impl ReaderState {
    pub(super) fn observe(&mut self, error: bool, eof: bool) -> bool {
        if *self != Self::Ready {
            return false;
        }
        if error {
            *self = Self::Failed;
            return false;
        }
        if eof {
            *self = Self::Ended;
        }
        true
    }

    /// Once the negotiated type changes, a failed refresh leaves no valid
    /// layout for later buffers. Keep the original error for this call.
    pub(super) fn refresh_format<T, E>(&mut self, format: Result<T, E>) -> Result<T, E> {
        if format.is_err() {
            *self = Self::Failed;
        }
        format
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrecognized_changed_format_latches_failure_with_original_error() {
        for eof in [false, true] {
            let mut state = ReaderState::Ready;
            assert!(state.observe(false, eof));
            assert_eq!(state.refresh_format(Ok::<_, i32>(42)), Ok(42));
            assert_eq!(
                state,
                if eof {
                    ReaderState::Ended
                } else {
                    ReaderState::Ready
                }
            );
            assert_eq!(state.refresh_format(Err::<i32, _>(-42)), Err(-42));
            assert_eq!(state, ReaderState::Failed);
            assert!(!state.observe(false, false));
        }
    }

    #[test]
    fn fatal_flag_blocks_following_polls_even_when_eof_was_reported_too() {
        for eof in [false, true] {
            let mut state = ReaderState::default();
            assert!(state.observe(false, false));
            assert!(!state.observe(true, eof));
            assert_eq!(state, ReaderState::Failed);
            assert!(!state.observe(false, true));
            assert_eq!(state, ReaderState::Failed);
        }
    }

    #[test]
    fn eof_can_deliver_its_last_sample_but_does_not_reopen_on_later_polls() {
        let mut state = ReaderState::default();
        assert!(state.observe(false, true));
        assert_eq!(state, ReaderState::Ended);
        assert!(!state.observe(false, false));
        assert_eq!(state, ReaderState::Ended);
    }
}
