// SPDX-License-Identifier: GPL-3.0-only
//! Reference CPU BGRA -> NV12 converter for SDR BT.709 limited range.
//! GPU conversion may replace this path after equivalent output is verified.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConversionError { Dimensions, Stride, Input, Output }

/// Input is top-down BGRA8 with optional row padding; output is tightly packed
/// NV12, full-size Y plane followed by interleaved 2x2-subsampled UV.
/// Alpha is ignored. Source must already be SDR, not HDR or linear RGB.
pub fn bgra_to_nv12(
    width: usize, height: usize, stride: usize, source: &[u8], output: &mut [u8],
) -> Result<(), ConversionError> {
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
        return Err(ConversionError::Dimensions);
    }
    let row = width.checked_mul(4).ok_or(ConversionError::Dimensions)?;
    if stride < row { return Err(ConversionError::Stride); }
    let required = stride.checked_mul(height - 1).and_then(|n| n.checked_add(row))
        .ok_or(ConversionError::Input)?;
    let pixels = width.checked_mul(height).ok_or(ConversionError::Dimensions)?;
    let bytes = pixels.checked_add(pixels / 2).ok_or(ConversionError::Output)?;
    if source.len() < required { return Err(ConversionError::Input); }
    if output.len() != bytes { return Err(ConversionError::Output); }
    let (y_plane, uv_plane) = output.split_at_mut(pixels);
    // Q16 coefficients for BT.709 studio range. Chroma coefficients sum to 0.
    let pixel = |offset: usize| {
        let b = i32::from(source[offset]);
        let g = i32::from(source[offset + 1]);
        let r = i32::from(source[offset + 2]);
        (r,g,b)
    };
    for y in (0..height).step_by(2) {
        for x in (0..width).step_by(2) {
            let mut cb = 0;
            let mut cr = 0;
            for dy in 0..2 {
                for dx in 0..2 {
                    let (r,g,b) = pixel((y+dy)*stride+(x+dx)*4);
                    let luma = 16 + ((11966*r + 40254*g + 4063*b + 32768) >> 16);
                    y_plane[(y+dy)*width+x+dx] = luma.clamp(16,235) as u8;
                    cb += -6596*r - 22188*g + 28784*b;
                    cr += 28784*r - 26145*g - 2639*b;
                }
            }
            let offset = (y/2)*width+x;
            uv_plane[offset] = (128 + ((cb + 131072) >> 18)).clamp(16,240) as u8;
            uv_plane[offset+1] = (128 + ((cr + 131072) >> 18)).clamp(16,240) as u8;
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
            ([0,0,0,255], [16,128,128]),
            ([255,255,255,0], [235,128,128]),
            ([0,0,255,255], [63,102,240]),
            ([255,0,0,255], [32,240,118]),
        ] {
            let mut src = [99; 20];
            for offset in [0,4,12,16] { src[offset..offset+4].copy_from_slice(&pixel); }
            let mut out = [0;6];
            bgra_to_nv12(2,2,12,&src,&mut out).unwrap();
            assert_eq!(out, [expected[0],expected[0],expected[0],expected[0],expected[1],expected[2]]);
        }
    }
    #[test]
    fn malformed_layout_is_rejected_without_touching_output() {
        let mut out = [77;6];
        for (w,h,stride,len) in [(3,2,12,24),(2,2,7,14),(2,2,12,19),(usize::MAX-1,2,8,20)] {
            assert!(bgra_to_nv12(w,h,stride,&[0;24][..len],&mut out).is_err());
            assert_eq!(out,[77;6]);
        }
        assert!(bgra_to_nv12(2,2,8,&[0;16],&mut [0;5]).is_err());
    }
}
