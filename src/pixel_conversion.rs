// SPDX-License-Identifier: GPL-3.0-only
//! Reference CPU BGRA -> NV12 converter for SDR BT.709 limited range.
//! GPU conversion may replace this path after equivalent output is verified.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionError {
    Dimensions,
    Stride,
    Input,
    Output,
}

/// Input is top-down BGRA8 with optional row padding; output is tightly packed
/// NV12, full-size Y plane followed by interleaved 2x2-subsampled UV.
/// Alpha is ignored. Source must already be SDR, not HDR or linear RGB.
pub fn bgra_to_nv12(
    width: usize,
    height: usize,
    stride: usize,
    source: &[u8],
    output: &mut [u8],
) -> Result<(), ConversionError> {
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
        return Err(ConversionError::Dimensions);
    }
    let row = width.checked_mul(4).ok_or(ConversionError::Dimensions)?;
    if stride < row {
        return Err(ConversionError::Stride);
    }
    let required = stride
        .checked_mul(height - 1)
        .and_then(|n| n.checked_add(row))
        .ok_or(ConversionError::Input)?;
    let pixels = width
        .checked_mul(height)
        .ok_or(ConversionError::Dimensions)?;
    let bytes = pixels
        .checked_add(pixels / 2)
        .ok_or(ConversionError::Output)?;
    if source.len() < required {
        return Err(ConversionError::Input);
    }
    if output.len() != bytes {
        return Err(ConversionError::Output);
    }
    let (y_plane, uv_plane) = output.split_at_mut(pixels);
    // Q16 coefficients for BT.709 studio range. Chroma coefficients sum to 0.
    for (luma, source_row) in y_plane
        .chunks_exact_mut(width)
        .zip(source[..required].chunks(stride))
    {
        for (sample, &[b, g, r, _]) in luma.iter_mut().zip(source_row[..row].as_chunks::<4>().0) {
            let [b, g, r] = [b, g, r].map(i32::from);
            let y = 16 + ((11966 * r + 40254 * g + 4063 * b + 32768) >> 16);
            *sample = y.clamp(16, 235) as u8;
        }
    }
    for (y, uv) in uv_plane.chunks_exact_mut(width).enumerate() {
        let pos = y * 2 * stride;
        let top = &source[pos..pos + row];
        let bottom = &source[pos + stride..pos + stride + row];
        for ((uv, &[b0, g0, r0, _, b1, g1, r1, _]), &[b2, g2, r2, _, b3, g3, r3, _]) in uv
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(top.as_chunks::<8>().0)
            .zip(bottom.as_chunks::<8>().0)
        {
            let r = i32::from(r0) + i32::from(r1) + i32::from(r2) + i32::from(r3);
            let g = i32::from(g0) + i32::from(g1) + i32::from(g2) + i32::from(g3);
            let b = i32::from(b0) + i32::from(b1) + i32::from(b2) + i32::from(b3);
            let cb = -6596 * r - 22188 * g + 28784 * b;
            let cr = 28784 * r - 26145 * g - 2639 * b;
            *uv = [
                (128 + ((cb + 131072) >> 18)).clamp(16, 240) as u8,
                (128 + ((cr + 131072) >> 18)).clamp(16, 240) as u8,
            ];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limited_range_and_chroma_order_with_padded_rows() {
        for (pixel, expected) in [
            ([0, 0, 0, 255], [16, 128, 128]),
            ([255, 255, 255, 0], [235, 128, 128]),
            ([0, 0, 255, 255], [63, 102, 240]),
            ([255, 0, 0, 255], [32, 240, 118]),
        ] {
            let mut src = [99; 20];
            for offset in [0, 4, 12, 16] {
                src[offset..offset + 4].copy_from_slice(&pixel);
            }
            let mut out = [0; 6];
            bgra_to_nv12(2, 2, 12, &src, &mut out).unwrap();
            assert_eq!(
                out,
                [
                    expected[0],
                    expected[0],
                    expected[0],
                    expected[0],
                    expected[1],
                    expected[2]
                ]
            );
        }
    }
    #[test]
    fn mixed_colors_preserve_each_chroma_block_and_ignore_row_padding() {
        // Distinct chroma per quadrant, with no trailing padding on the last row.
        let source = [
            0, 0, 255, 0, 0, 255, 0, 57, 255, 0, 0, 114, 255, 255, 255, 171, 17, 99, 251, 20, 30,
            40, 81, 0, 0, 0, 138, 30, 40, 200, 195, 80, 100, 110, 252, 17, 99, 251, 240, 10, 50,
            162, 100, 100, 100, 219, 1, 2, 3, 20, 50, 100, 150, 77, 17, 99, 251, 60, 150, 220, 243,
            170, 255, 10, 44, 80, 100, 200, 101, 20, 120, 180, 158,
        ];
        let mut out = [0; 24];
        bgra_to_nv12(4, 4, 19, &source, &mut out).unwrap();
        assert_eq!(
            out,
            [
                63, 173, 32, 235, 43, 16, 79, 102, 46, 102, 18, 108, 152, 185, 119, 124, 99, 132,
                148, 144, 137, 113, 104, 153
            ]
        );
    }
    #[test]
    fn malformed_layout_is_rejected_without_touching_output() {
        let mut out = [77; 6];
        for (w, h, stride, len) in [
            (3, 2, 12, 24),
            (2, 2, 7, 14),
            (2, 2, 12, 19),
            (usize::MAX - 1, 2, 8, 20),
        ] {
            assert!(bgra_to_nv12(w, h, stride, &[0; 24][..len], &mut out).is_err());
            assert_eq!(out, [77; 6]);
        }
        assert!(bgra_to_nv12(2, 2, 8, &[0; 16], &mut [0; 5]).is_err());
    }
}
