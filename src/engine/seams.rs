//! Seams multiplataforma del engine.
//!
//! Los tipos concretos siguen viviendo detrás de módulos `cfg` y en
//! `crates/platform`; estos traits son el contrato estable que el núcleo puede
//! usar sin depender de ScreenCaptureKit, PipeWire, X11 o del backing concreto
//! de un frame (memoria CPU, IOSurface o, más adelante, DMA-BUF/Vulkan).

use std::any::Any;
use std::sync::Arc;

/// Metadatos comunes de un frame de vídeo, independientemente de su backing.
///
/// La CPU sigue accediendo por la API segura concreta de `PixelBuffer`; este
/// trait separa lo que compositores/codificadores necesitan para negociar
/// formato y tamaño. Un frame DMA-BUF/Vulkan podrá implementarlo sin exponer
/// memoria CPU ni `unsafe` al crate principal.
pub trait VideoFrame: Send + Sync {
    fn width(&self) -> usize;
    fn height(&self) -> usize;
    fn pixel_format(&self) -> u32;
    fn is_planar(&self) -> bool;
    fn is_bt601(&self) -> bool;
    fn is_p3(&self) -> bool;
}

impl VideoFrame for platform::cv::PixelBuffer {
    fn width(&self) -> usize {
        self.width()
    }

    fn height(&self) -> usize {
        self.height()
    }

    fn pixel_format(&self) -> u32 {
        self.pixel_format()
    }

    fn is_planar(&self) -> bool {
        self.is_planar()
    }

    fn is_bt601(&self) -> bool {
        self.is_bt601()
    }

    fn is_p3(&self) -> bool {
        self.is_p3()
    }
}

/// Ciclo de vida de una captura abierta. Al soltar el handle se detiene.
///
/// `needs_restart` permite al núcleo reabrir dispositivos físicos sin conocer
/// AVFoundation/V4L2; fuentes que no se degradan así (pantalla, navegador,
/// archivo) usan la implementación por defecto.
pub trait CaptureSession: Send + Sync + 'static {
    fn as_any(&self) -> &dyn Any;

    fn needs_restart(&self, _follow_default: bool) -> bool {
        false
    }
}

pub type CaptureSessionHandle = Arc<dyn CaptureSession>;

impl CaptureSession for super::devices::ScreenCapture {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl CaptureSession for super::devices::AvCapture {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn needs_restart(&self, follow_default: bool) -> bool {
        super::devices::AvCapture::needs_restart(self, follow_default)
    }
}

impl CaptureSession for super::media::VideoPlayer {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl CaptureSession for super::browser::BrowserCapture {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::sys::{BufferPool, ColorMatrix, PIXEL_FORMAT_NV12_VIDEO_RANGE};

    #[test]
    fn pixel_buffer_implements_the_cross_platform_frame_contract() {
        let pool =
            BufferPool::new(320, 240, PIXEL_FORMAT_NV12_VIDEO_RANGE, ColorMatrix::Bt601).unwrap();
        let frame = pool.next().unwrap();
        let seam: &dyn VideoFrame = &frame;
        assert_eq!((seam.width(), seam.height()), (320, 240));
        assert_eq!(seam.pixel_format(), PIXEL_FORMAT_NV12_VIDEO_RANGE);
        assert!(seam.is_planar());
        assert!(seam.is_bt601());
    }

    #[test]
    fn capture_sessions_are_type_erased_without_losing_identity() {
        struct Dummy(u32);
        impl CaptureSession for Dummy {
            fn as_any(&self) -> &dyn Any {
                self
            }
        }
        let session: CaptureSessionHandle = Arc::new(Dummy(7));
        assert!(!session.needs_restart(true));
        assert_eq!(
            session.as_any().downcast_ref::<Dummy>().map(|d| d.0),
            Some(7)
        );
    }
}
