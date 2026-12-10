//! Fuente de vídeo en Linux.
//!
//! AVAssetReader es específico de macOS. El backend Linux usará un demux/decoder
//! nativo (GStreamer, FFmpeg si se decide explícitamente, o Vulkan Video); este
//! módulo conserva la API mientras tanto.

use super::audio::AudioInput;
use super::capture::FrameSlot;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Ajustes que cambian sin reiniciar la reproducción.
pub struct VideoControl {
    pub audio: Arc<AudioInput>,
    pub looping: AtomicBool,
}

impl Default for VideoControl {
    fn default() -> Self {
        Self { audio: Arc::new(AudioInput::default()), looping: AtomicBool::new(true) }
    }
}

/// Reproduce mientras existe; al soltarlo se detiene.
pub struct VideoPlayer {
    cancelled: Arc<AtomicBool>,
    control: Arc<VideoControl>,
}

impl VideoPlayer {
    pub fn start(path: &str, _slot: Arc<FrameSlot>, control: Arc<VideoControl>, _active: Arc<AtomicBool>, _fps: u32) -> Self {
        if !path.is_empty() {
            log::warn!("Reproducción de archivos de vídeo en Linux aún no implementada: {path}");
        }
        Self { cancelled: Arc::new(AtomicBool::new(false)), control }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.control.audio.clear();
    }
}
