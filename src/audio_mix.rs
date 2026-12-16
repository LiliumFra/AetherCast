// SPDX-License-Identifier: GPL-3.0-only
//! Reference stereo PCM16 mixer. Sources must already be time-aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixError {
    Layout,
    Gain,
    Limit,
}
#[derive(Clone, Copy)]
pub struct Track<'a> {
    pub pcm: &'a [i16],
    pub channels: u8,
    /// Linear gain: 1000 is unity, 0 is muted.
    pub gain_permille: u16,
}
/// Mix mono or stereo tracks into stereo. Accumulate in i64 and saturate only
/// once after summing, avoiding order-dependent clipping. Empty tracks = silence.
pub fn mix_stereo(tracks: &[Track<'_>], frames: usize, out: &mut Vec<i16>) -> Result<(), MixError> {
    if tracks.len() > 32 || frames > 48_000 {
        return Err(MixError::Limit);
    }
    // Validate even the muted sources; never change the input contract.
    let mut count = 0;
    for track in tracks {
        if ![1, 2].contains(&track.channels)
            || track.pcm.len() != frames * usize::from(track.channels)
        {
            return Err(MixError::Layout);
        }
        if track.gain_permille > 4000 {
            return Err(MixError::Gain);
        }
        if track.gain_permille != 0 {
            count += 1;
        }
    }
    out.resize(frames * 2, 0);
    if count == 0 {
        out.fill(0);
        return Ok(());
    }
    let mut compact;
    let active = if count == tracks.len() {
        tracks
    } else {
        compact = [Track {
            pcm: &[],
            channels: 1,
            gain_permille: 0,
        }; 32];
        for (slot, track) in compact
            .iter_mut()
            .zip(tracks.iter().filter(|s| s.gain_permille != 0))
        {
            *slot = *track;
        }
        &compact[..count]
    };
    for (i, frame) in out.chunks_exact_mut(2).enumerate() {
        let mut sum = [0i64; 2];
        for track in active {
            let j = i * usize::from(track.channels);
            let g = i64::from(track.gain_permille);
            sum[0] += i64::from(track.pcm[j]) * g;
            sum[1] += i64::from(track.pcm[j + usize::from(track.channels - 1)]) * g;
        }
        for c in 0..2 {
            let rounded = (sum[c] + 500 * sum[c].signum()) / 1000;
            frame[c] = rounded.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i16;
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn muting_does_not_bypass_input_validation_or_keep_old_output() {
        let mut out = vec![1234; 8];
        let muted = Track {
            pcm: &[1000, -2000],
            channels: 1,
            gain_permille: 0,
        };
        mix_stereo(&[muted], 2, &mut out).unwrap();
        assert_eq!(out, [0; 4]);
        let stereo = Track {
            pcm: &[1, 2],
            channels: 2,
            gain_permille: 0,
        };
        assert_eq!(mix_stereo(&[stereo], 2, &mut out), Err(MixError::Layout));
        assert_eq!(out, [0; 4]);
    }
    #[test]
    fn mono_pan_gain_and_single_saturation() {
        let a = [30_000, -30_000];
        let b = [20_000, -20_000, -20_000, 20_000];
        let mut out = Vec::new();
        mix_stereo(
            &[
                Track {
                    pcm: &a,
                    channels: 1,
                    gain_permille: 1000,
                },
                Track {
                    pcm: &b,
                    channels: 2,
                    gain_permille: 500,
                },
            ],
            2,
            &mut out,
        )
        .unwrap();
        assert_eq!(out, [32767, 20000, -32768, -20000]);
        mix_stereo(&[], 2, &mut out).unwrap();
        assert_eq!(out, [0; 4]);
        assert!(
            mix_stereo(
                &[Track {
                    pcm: &a,
                    channels: 2,
                    gain_permille: 1000
                }],
                2,
                &mut out
            )
            .is_err()
        );
        assert_eq!(out, [0; 4]);
    }
}
