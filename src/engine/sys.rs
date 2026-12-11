//! Utilidades comunes sobre los buffers de vídeo y el tiempo de la plataforma.

#[cfg(target_os = "macos")]
pub use platform::cf::{as_cfdict, dict, set_bool};
use super::seams::VideoFrame;
pub use platform::cv::{BufferPool, ColorMatrix, PixelBuffer};

pub use crate::timing::{now_ns, video_ticks};

/// Formatos de píxel compartidos por los backends (`FourCC` de CoreVideo).
pub const PIXEL_FORMAT_32BGRA: u32 = platform::cv::PIXEL_FORMAT_32BGRA;
pub const PIXEL_FORMAT_NV12_VIDEO_RANGE: u32 = platform::cv::PIXEL_FORMAT_NV12_VIDEO_RANGE;
pub const PIXEL_FORMAT_NV12_FULL_RANGE: u32 = platform::cv::PIXEL_FORMAT_NV12_FULL_RANGE;
pub const PIXEL_FORMAT_R8: u32 = platform::cv::PIXEL_FORMAT_R8;


/// ¿La imagen es negra (o casi)? Muestrea una rejilla de 48×27 puntos del plano
/// de luma (NV12) o de los colores (BGRA): barato, sólo para avisos.
pub fn is_black(frame: &PixelBuffer) -> bool {
    let metadata: &dyn VideoFrame = frame;
    let (w, h) = (metadata.width(), metadata.height());
    if w == 0 || h == 0 {
        return false;
    }
    let planar = metadata.is_planar();
    if !planar && metadata.pixel_format() != PIXEL_FORMAT_32BGRA {
        return false;
    }
    let Some(lock) = frame.lock_read() else { return false };
    let Some(plane) = lock.plane(0) else { return false };
    let bytes_per_pixel = if planar { 1 } else { 4 };
    for gy in 0..27 {
        let y = (gy * 2 + 1) * h / 54;
        for gx in 0..48 {
            let x = (gx * 2 + 1) * w / 96;
            let at = y * plane.stride + x * bytes_per_pixel;
            let value = if planar {
                plane.data.get(at).copied()
            } else {
                plane.data.get(at..at + 3).map(|px| px[0].max(px[1]).max(px[2]))
            };
            let Some(value) = value else { return false };
            // Negro en rango vídeo es 16; se deja margen para el ruido.
            if value > 30 {
                return false;
            }
        }
    }
    true
}
