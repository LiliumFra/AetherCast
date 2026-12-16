// SPDX-License-Identifier: GPL-3.0-only
//! Validates the extensible layout before packet bytes are interpreted.
//! No COM, capture device or audio routing is required to test the contract.

pub(super) fn extensible_subtype(wave: &[u8], channels: u16, container: u16) -> Option<u16> {
    let declared = usize::from(u16::from_le_bytes(wave.get(16..18)?.try_into().ok()?));
    if declared < 22 {
        return None;
    }
    let extension = wave.get(18..18 + declared)?;
    let valid = u16::from_le_bytes([extension[0], extension[1]]);
    if valid == 0 || valid > container {
        return None;
    }
    let guid = &extension[6..22];
    if guid[4..] != [0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113] || guid[1..4] != [0, 0, 0] {
        return None;
    }
    let tag = u16::from(guid[0]);
    let mask = u32::from_le_bytes(extension[2..6].try_into().ok()?);
    // An unspecified mask is allowed. A specified mask cannot describe
    // fewer or more samples per frame than the converter will consume.
    if (mask != 0 && mask.count_ones() != u32::from(channels))
        || (tag == 3 && (valid != 32 || container != 32))
    {
        return None;
    }
    Some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(valid: u16, mask: u32, tag: u8) -> Vec<u8> {
        let mut wave = vec![0; 40];
        wave[16..18].copy_from_slice(&22u16.to_le_bytes());
        wave[18..20].copy_from_slice(&valid.to_le_bytes());
        wave[20..24].copy_from_slice(&mask.to_le_bytes());
        wave[24..40].copy_from_slice(&[tag, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113]);
        wave
    }

    #[test]
    fn declared_speakers_must_match_channel_count() {
        for (channels, mask) in [(1, 4), (2, 3), (2, 0x600), (2, 0), (1, 0)] {
            assert_eq!(
                extensible_subtype(&descriptor(20, mask, 1), channels, 24),
                Some(1)
            );
        }
        for (channels, mask) in [(1, 3), (2, 4), (2, 7)] {
            assert_eq!(
                extensible_subtype(&descriptor(20, mask, 1), channels, 24),
                None
            );
        }
    }

    #[test]
    fn declared_extension_and_float_precision_must_match() {
        let mut float = descriptor(32, 3, 3);
        assert_eq!(extensible_subtype(&float, 2, 32), Some(3));
        assert_eq!(extensible_subtype(&float[..39], 2, 32), None);
        float[16..18].copy_from_slice(&23u16.to_le_bytes());
        assert_eq!(extensible_subtype(&float, 2, 32), None);
        assert_eq!(extensible_subtype(&descriptor(24, 3, 3), 2, 32), None);
    }
}
