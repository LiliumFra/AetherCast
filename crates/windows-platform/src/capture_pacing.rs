// SPDX-License-Identifier: GPL-3.0-only

/// A 100 ns WinRT interval. A full output interval can skip an extra VSync
/// and undershoot the encoder (for example, 60 fps on a 75 Hz display).
fn interval_ticks(output_fps: u32) -> Option<i64> {
    (1..=240)
        .contains(&output_fps)
        .then(|| 5_000_000 / i64::from(output_fps))
}

#[cfg(windows)]
pub(super) fn apply(
    session: &windows::Graphics::Capture::GraphicsCaptureSession,
    output_fps: u32,
) -> bool {
    interval_ticks(output_fps).is_some_and(|ticks| {
        session
            .SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: ticks })
            .is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::interval_ticks;

    #[test]
    fn uses_positive_half_interval_in_winrt_ticks() {
        for (fps, expected) in [(1, 5_000_000), (30, 166_666), (60, 83_333), (240, 20_833)] {
            assert_eq!(interval_ticks(fps), Some(expected));
        }
        for fps in [0, 241, u32::MAX] {
            assert_eq!(interval_ticks(fps), None);
        }
    }

    #[test]
    fn vsync_model_does_not_undershoot_common_output_rates() {
        for fps in [30, 60] {
            let seconds = interval_ticks(fps).unwrap() as f64 / 10_000_000.0;
            for hz in [59.94, 60.0, 75.0, 120.0, 144.0, 165.0, 180.0, 240.0] {
                let delivered = hz / (seconds * hz).ceil().max(1.0);
                assert!(
                    delivered >= f64::from(fps).min(hz) - 0.1,
                    "{fps}fps, {hz}Hz"
                );
            }
        }
    }
}
