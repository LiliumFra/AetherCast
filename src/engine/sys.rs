//! Utilidades comunes sobre CoreFoundation / CoreVideo.

pub use platform::cf::{as_cfdict, dict, set_bool};
pub use platform::cv::{BufferPool, ColorMatrix, PixelBuffer};

pub use crate::timing::{now_ns, video_ticks};

/// Espera `total` en pasos de 100 ms para atender pronto una cancelación.
/// `false` si se canceló antes de acabar.
pub fn sleep_unless(cancelled: &std::sync::atomic::AtomicBool, total: std::time::Duration) -> bool {
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    let until = Instant::now() + total;
    while Instant::now() < until {
        if cancelled.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// ¿La imagen es negra (o casi)? Muestrea una rejilla de 48×27 puntos del plano
/// de luma (NV12) o de los colores (BGRA): barato, sólo para avisos.
pub fn is_black(frame: &PixelBuffer) -> bool {
    use objc2_core_video::kCVPixelFormatType_32BGRA;
    let (w, h) = (frame.width(), frame.height());
    if w == 0 || h == 0 {
        return false;
    }
    let planar = frame.is_planar();
    if !planar && frame.pixel_format() != kCVPixelFormatType_32BGRA {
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
