// SPDX-License-Identifier: GPL-3.0-only
//! Pack active BGRA rows in the displayed orientation, before YUV subsampling.
//!
//! DXGI supplies an unrotated surface (Microsoft Desktop Duplication API).
//! The separate CPU orientation pass is informed by the Windows port of
//! JFEspanolito/midulive, c2d4ba4e77505cbe1612239d01668fff734bb9b8.

#[derive(Clone, Copy)]
pub(super) enum Orientation {
    Upright,
    Right,
    Inverted,
    Left,
}

pub(super) struct PackedRows {
    raw_width: usize,
    raw_height: usize,
    width: usize,
    height: usize,
    orientation: Orientation,
}

impl PackedRows {
    pub(super) fn new(
        raw_width: usize,
        raw_height: usize,
        orientation: Orientation,
    ) -> Option<Self> {
        if raw_width == 0
            || raw_height == 0
            || raw_width.max(raw_height) > 7680
            || raw_width.min(raw_height) > 4320
            || raw_width % 2 != 0
            || raw_height % 2 != 0
        {
            return None;
        }
        let (width, height) = match orientation {
            Orientation::Upright | Orientation::Inverted => (raw_width, raw_height),
            Orientation::Right | Orientation::Left => (raw_height, raw_width),
        };
        Some(Self {
            raw_width,
            raw_height,
            width,
            height,
            orientation,
        })
    }

    pub(super) fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Input is one active row, with no driver padding; output is a full packed image.
    pub(super) fn write_row(&self, y: usize, pixels: &[u8], output: &mut [u8]) {
        if matches!(self.orientation, Orientation::Upright) {
            let stride = self.width * 4;
            output[y * stride..(y + 1) * stride].copy_from_slice(pixels);
            return;
        }
        for (x, pixel) in pixels.chunks_exact(4).enumerate() {
            let (col, row) = match self.orientation {
                Orientation::Right => (self.raw_height - 1 - y, x),
                Orientation::Inverted => (self.raw_width - 1 - x, self.raw_height - 1 - y),
                Orientation::Left => (y, self.raw_width - 1 - x),
                Orientation::Upright => unreachable!("handled by the row-copy fast path"),
            };
            let offset = (row * self.width + col) * 4;
            output[offset..offset + 4].copy_from_slice(pixel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel_conversion;

    #[test]
    fn portrait_and_inverted_desktop_preserve_pixel_channels_and_corners() {
        let rows = [
            [1u8, 21, 41, 61, 2, 22, 42, 62, 3, 23, 43, 63, 4, 24, 44, 64],
            [5u8, 25, 45, 65, 6, 26, 46, 66, 7, 27, 47, 67, 8, 28, 48, 68],
        ];
        for (orientation, dimensions, ids) in [
            (Orientation::Upright, (4, 2), [1, 2, 3, 4, 5, 6, 7, 8]),
            (Orientation::Right, (2, 4), [5, 1, 6, 2, 7, 3, 8, 4]),
            (Orientation::Inverted, (4, 2), [8, 7, 6, 5, 4, 3, 2, 1]),
            (Orientation::Left, (2, 4), [4, 8, 3, 7, 2, 6, 1, 5]),
        ] {
            let layout = PackedRows::new(4, 2, orientation).unwrap();
            let mut out = [0; 32];
            for (y, row) in rows.iter().enumerate() {
                layout.write_row(y, row, &mut out);
            }
            assert_eq!(layout.dimensions(), dimensions);
            assert_eq!(out.chunks_exact(4).map(|p| p[0]).collect::<Vec<_>>(), ids);
            for p in out.chunks_exact(4) {
                assert_eq!(p, [p[0], p[0] + 20, p[0] + 40, p[0] + 60]);
            }

            // The existing converter must see the rotated geometry, not just rotated bytes.
            let (w, h) = dimensions;
            let mut nv12 = [0; 12];
            pixel_conversion::bgra_to_nv12(w, h, w * 4, &out, &mut nv12).unwrap();
            let expected: Vec<u8> = ids
                .iter()
                .map(|id| {
                    let (r, g, b) = (i32::from(*id) + 40, i32::from(*id) + 20, i32::from(*id));
                    (16 + (11966 * r + 40254 * g + 4063 * b + 32768) / 65536) as u8
                })
                .collect();
            assert_eq!(&nv12[..8], expected);
        }
    }

    #[test]
    fn bounds_allow_large_portrait_but_reject_bad_sizes() {
        assert_eq!(
            PackedRows::new(7680, 4320, Orientation::Right)
                .unwrap()
                .dimensions(),
            (4320, 7680)
        );
        for (w, h) in [(0, 2), (4, 3), (7682, 3000), (4400, 4400), (usize::MAX, 2)] {
            assert!(PackedRows::new(w, h, Orientation::Right).is_none());
        }
    }
}
