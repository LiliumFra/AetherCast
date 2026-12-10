//! Segmentación de persona en Linux.
//!
//! La implementación inicial deja la función desactivada: publicar una máscara
//! inventada sería peor que mostrar la cámara sin recorte. El punto de integración
//! ya comparte la API con macOS para añadir un modelo ONNX/tract sin tocar el engine.

use super::capture::{FrameSlot, MaskedSlot};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Segmenter {
    pub output: Arc<MaskedSlot>,
    pub fast: bool,
    stop: Arc<AtomicBool>,
}

impl Segmenter {
    pub fn start(_input: Arc<FrameSlot>, fast: bool, _active: Arc<AtomicBool>) -> Self {
        log::warn!("Quitar el fondo aún no está disponible en Linux (pendiente modelo ONNX/tract)");
        Self { output: Arc::new(MaskedSlot::default()), fast, stop: Arc::new(AtomicBool::new(false)) }
    }
}

impl Drop for Segmenter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
