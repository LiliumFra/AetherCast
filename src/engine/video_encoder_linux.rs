//! Codificador de vídeo en Linux.
//!
//! Punto de integración del backend OpenH264/NVENC/Vulkan Video. La primera
//! etapa conserva exactamente la API del codificador de macOS para que el engine
//! sea multiplataforma; las sesiones fallan de forma explícita hasta añadir el
//! backend real en `crates/platform`.

use super::flv::{self, MediaPacket};
use super::sys::PixelBuffer;
use crate::config::{EncoderKind, H264Profile, RateControl};
use anyhow::{Result, bail};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

#[derive(Clone, Debug)]
pub struct VideoEncoderConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub keyframe_sec: u32,
    pub kind: EncoderKind,
    pub profile: H264Profile,
    pub rate_control: RateControl,
    pub real_time: bool,
    pub quality: Option<f32>,
}

pub type PacketSink = Box<dyn Fn(MediaPacket) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyframeNeed {
    Now,
    Recovery,
}

pub type KeyframeRequester = Arc<dyn Fn(Option<u8>, KeyframeNeed) + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub struct FrameTick {
    pub index: u64,
    pub fps: u32,
    pub align: u64,
}

const RECOVERY_MAX_WAIT_SEC: u64 = 3;
const NO_GOP: u64 = u64::MAX;

pub struct KeyframeClock(Mutex<ClockState>);

struct ClockState {
    now: bool,
    recovery: bool,
    last_gop: u64,
    last_key_tick: u64,
    decided: Option<(u64, bool)>,
}

impl KeyframeClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(ClockState {
            now: true,
            recovery: false,
            last_gop: NO_GOP,
            last_key_tick: NO_GOP,
            decided: None,
        })))
    }

    fn request(&self, need: KeyframeNeed) {
        let mut state = self.0.lock();
        match need {
            KeyframeNeed::Now => state.now = true,
            KeyframeNeed::Recovery => state.recovery = true,
        }
    }

    fn decide(&self, tick: FrameTick, keyframe_sec: u32) -> bool {
        let mut state = self.0.lock();
        if let Some((index, keyframe)) = state.decided
            && index == tick.index
        {
            return keyframe;
        }
        if !tick.index.is_multiple_of(tick.align.max(1)) {
            return false;
        }
        let fps = u64::from(tick.fps.max(1));
        let gop_ticks = (fps * u64::from(keyframe_sec.clamp(1, 10))).max(1);
        let gop = tick.index / gop_ticks;
        let scheduled = std::mem::replace(&mut state.last_gop, gop) != gop;
        let now = std::mem::take(&mut state.now);
        let recovery = state.recovery && {
            let max_wait = RECOVERY_MAX_WAIT_SEC * fps;
            let until_next = gop_ticks - tick.index % gop_ticks;
            let last = state.last_key_tick;
            until_next > max_wait && (last == NO_GOP || tick.index.saturating_sub(last) >= max_wait)
        };
        let keyframe = scheduled || now || recovery;
        if keyframe {
            state.recovery = false;
            state.last_key_tick = tick.index;
        }
        state.decided = Some((tick.index, keyframe));
        keyframe
    }
}

struct EncodedOutput {
    encoded: platform::h264::EncodedFrame,
    pts_ms: u64,
}

fn one_output(encoded: platform::h264::EncodedFrame, pts_ms: u64) -> Vec<EncodedOutput> {
    vec![EncodedOutput { encoded, pts_ms }]
}

fn vulkan_outputs(frames: Vec<platform::vulkan_video::VulkanEncodedFrame>) -> Vec<EncodedOutput> {
    frames
        .into_iter()
        .map(|frame| EncodedOutput {
            encoded: frame.frame,
            pts_ms: frame.pts_ms,
        })
        .collect()
}

enum LinuxEncoderBackend {
    VulkanVideo(platform::vulkan_video::VulkanVideoEncoder),
    Nvenc(platform::nvenc::NvencH264Encoder),
    OpenH264(platform::h264::H264Encoder),
}

impl LinuxEncoderBackend {
    fn encode_nv12(
        &mut self,
        frame: &PixelBuffer,
        keyframe: bool,
        pts_ms: u64,
    ) -> Result<Vec<EncodedOutput>, String> {
        match self {
            Self::VulkanVideo(encoder) => encoder
                .encode_nv12(frame, keyframe, pts_ms)
                .map(vulkan_outputs),
            Self::Nvenc(encoder) => encoder
                .encode_nv12(frame, keyframe)
                .map(|encoded| one_output(encoded, pts_ms)),
            Self::OpenH264(encoder) => encoder
                .encode_nv12(frame, keyframe)
                .map(|encoded| one_output(encoded, pts_ms)),
        }
    }

    fn set_bitrate(&mut self, kbps: u32) -> bool {
        match self {
            Self::VulkanVideo(encoder) => encoder.set_bitrate(kbps),
            Self::Nvenc(encoder) => encoder.set_bitrate(kbps),
            Self::OpenH264(encoder) => encoder.set_bitrate(kbps),
        }
    }
}

pub struct VideoEncoder {
    cfg: VideoEncoderConfig,
    track: u8,
    input_size: (u32, u32),
    encoder: Mutex<LinuxEncoderBackend>,
    hardware: bool,
    bitrate_kbps: AtomicU32,
    encoded: AtomicU64,
    failed: AtomicU64,
    keyframes: Arc<KeyframeClock>,
    sink: Arc<PacketSink>,
}

impl VideoEncoder {
    pub fn new(cfg: &VideoEncoderConfig, sink: PacketSink) -> Result<Self> {
        Self::new_track(cfg, 0, (cfg.width, cfg.height), sink)
    }

    pub fn new_track(
        cfg: &VideoEncoderConfig,
        track: u8,
        input_size: (u32, u32),
        sink: PacketSink,
    ) -> Result<Self> {
        Self::new_in_group(cfg, track, input_size, sink, KeyframeClock::new())
    }

    pub fn new_in_group(
        cfg: &VideoEncoderConfig,
        track: u8,
        input_size: (u32, u32),
        sink: PacketSink,
        keyframes: Arc<KeyframeClock>,
    ) -> Result<Self> {
        // En NVIDIA, H264/HEVC hardware usa NVENC. H.264 conserva OpenH264
        // como fallback explícito hasta completar el backend multi-vendor de
        // Vulkan Video; así una configuración macOS sigue abriendo en Linux.
        let high_profile = cfg.profile == H264Profile::High;
        let mut backend = None;
        if cfg.kind == EncoderKind::HevcHardware {
            match platform::vulkan_video::VulkanVideoEncoder::new(
                platform::vulkan_video::VulkanVideoCodec::Hevc,
                cfg.width,
                cfg.height,
                cfg.fps,
                cfg.bitrate_kbps,
                cfg.keyframe_sec,
                cfg.rate_control == RateControl::Abr,
                cfg.real_time,
            ) {
                Ok(encoder) => {
                    log::info!("HEVC Linux: codificación Vulkan Video por hardware activa");
                    backend = Some(LinuxEncoderBackend::VulkanVideo(encoder));
                }
                Err(vulkan_error) => match platform::nvenc::NvencEncoder::new_hevc(
                    cfg.width,
                    cfg.height,
                    cfg.fps,
                    cfg.bitrate_kbps,
                    cfg.keyframe_sec,
                    cfg.rate_control == RateControl::Abr,
                    cfg.real_time,
                ) {
                    Ok(encoder) => {
                        log::info!("HEVC Linux: codificación NVENC por hardware activa");
                        backend = Some(LinuxEncoderBackend::Nvenc(encoder));
                    }
                    Err(nvenc_error) => bail!(
                        "HEVC hardware no está disponible en esta máquina Linux (Vulkan Video: {vulkan_error}; NVENC: {nvenc_error})"
                    ),
                },
            }
        } else if cfg.kind == EncoderKind::H264Hardware {
            let profile = match cfg.profile {
                H264Profile::Baseline => platform::nvenc::NvencH264Profile::Baseline,
                H264Profile::Main => platform::nvenc::NvencH264Profile::Main,
                H264Profile::High => platform::nvenc::NvencH264Profile::High,
            };
            match platform::vulkan_video::VulkanVideoEncoder::new(
                platform::vulkan_video::VulkanVideoCodec::H264,
                cfg.width,
                cfg.height,
                cfg.fps,
                cfg.bitrate_kbps,
                cfg.keyframe_sec,
                cfg.rate_control == RateControl::Abr,
                cfg.real_time,
            ) {
                Ok(encoder) => {
                    log::info!("H.264 Linux: codificación Vulkan Video por hardware activa");
                    backend = Some(LinuxEncoderBackend::VulkanVideo(encoder));
                }
                Err(vulkan_error) => {
                    log::warn!(
                        "Vulkan Video H.264 no disponible; se prueba NVENC/OpenH264: {vulkan_error}"
                    );
                    match platform::nvenc::NvencH264Encoder::new(
                        cfg.width,
                        cfg.height,
                        cfg.fps,
                        cfg.bitrate_kbps,
                        cfg.keyframe_sec,
                        profile,
                        cfg.rate_control == RateControl::Abr,
                        cfg.real_time,
                    ) {
                        Ok(encoder) => {
                            log::info!("H.264 Linux: codificación NVENC por hardware activa");
                            backend = Some(LinuxEncoderBackend::Nvenc(encoder));
                        }
                        Err(error) => {
                            log::warn!("NVENC no disponible; H.264 cae a OpenH264: {error}")
                        }
                    }
                }
            }
        }
        let hardware = matches!(
            backend,
            Some(LinuxEncoderBackend::Nvenc(_) | LinuxEncoderBackend::VulkanVideo(_))
        );
        let encoder = match backend {
            Some(backend) => backend,
            None => LinuxEncoderBackend::OpenH264(
                platform::h264::H264Encoder::new(
                    cfg.width,
                    cfg.height,
                    cfg.fps,
                    cfg.bitrate_kbps,
                    cfg.keyframe_sec,
                    high_profile,
                )
                .map_err(anyhow::Error::msg)?,
            ),
        };
        Ok(Self {
            cfg: cfg.clone(),
            track,
            input_size,
            encoder: Mutex::new(encoder),
            hardware,
            bitrate_kbps: AtomicU32::new(cfg.bitrate_kbps),
            encoded: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            keyframes,
            sink: Arc::new(sink),
        })
    }

    pub fn hardware(&self) -> Option<bool> {
        Some(self.hardware)
    }

    pub fn accepts_gpu_frames(&self) -> bool {
        matches!(
            &*self.encoder.lock(),
            LinuxEncoderBackend::VulkanVideo(_)
        )
    }

    pub fn bitrate_kbps(&self) -> u32 {
        self.bitrate_kbps.load(Ordering::Relaxed)
    }

    pub fn set_bitrate(&self, kbps: u32) -> bool {
        let kbps = kbps.clamp(100, 500_000);
        // Mantener el mutex evita que un frame entre entre el flush y la
        // recreación del encoder. Sus paquetes conservan el PTS original.
        let (changed, outputs) = {
            let mut backend = self.encoder.lock();
            match &mut *backend {
                LinuxEncoderBackend::VulkanVideo(encoder) => {
                    let drained = match encoder.flush() {
                        Ok(frames) => vulkan_outputs(frames),
                        Err(error) => {
                            log::warn!("vídeo Linux: no se pudo vaciar Vulkan Video antes del bitrate: {error}");
                            Vec::new()
                        }
                    };
                    let changed = encoder.set_bitrate(kbps);
                    if changed {
                        self.bitrate_kbps.store(kbps, Ordering::Relaxed);
                    }
                    (changed, drained)
                }
                _ => {
                    let changed = backend.set_bitrate(kbps);
                    if changed {
                        self.bitrate_kbps.store(kbps, Ordering::Relaxed);
                    }
                    (changed, Vec::new())
                }
            }
        };
        for output in outputs {
            self.emit_encoded(output.encoded, output.pts_ms);
        }
        changed
    }

    pub fn request(&self, need: KeyframeNeed) {
        self.keyframes.request(need);
    }

    fn keyframe_at(&self, tick: FrameTick) -> bool {
        self.keyframes.decide(tick, self.cfg.keyframe_sec)
    }

    #[cfg(test)]
    pub fn encode(&self, frame: &PixelBuffer, pts_ms: u64, duration_ms: u64) -> bool {
        let fps = self.cfg.fps.max(1);
        let tick = FrameTick {
            index: pts_ms * u64::from(fps) / 1000,
            fps,
            align: 1,
        };
        self.encode_at(frame, pts_ms, duration_ms, tick)
    }

    pub fn encode_at(
        &self,
        frame: &PixelBuffer,
        pts_ms: u64,
        _duration_ms: u64,
        tick: FrameTick,
    ) -> bool {
        let keyframe = self.keyframe_at(tick);
        if frame.width() as u32 != self.input_size.0 || frame.height() as u32 != self.input_size.1 {
            self.failed.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let outputs = self.encoder.lock().encode_nv12(frame, keyframe, pts_ms);
        let outputs = match outputs {
            Ok(outputs) => outputs,
            Err(error) => {
                log::warn!("vídeo Linux: {error}");
                self.failed.fetch_add(1, Ordering::Relaxed);
                return false;
            }
        };
        let mut ok = true;
        for output in outputs {
            ok &= self.emit_encoded(output.encoded, output.pts_ms);
        }
        ok
    }

    fn emit_encoded(&self, encoded: platform::h264::EncodedFrame, pts_ms: u64) -> bool {
        if encoded.avcc.is_empty() {
            // Frame omitido por control de bitrate: no es un fallo del pipeline.
            return true;
        }
        let hevc = self.cfg.kind.is_hevc();
        if let Some(config) = encoded.config {
            (self.sink)(flv::video_sequence_header_track(&config, hevc, self.track));
        }
        let len = encoded.avcc.len();
        let Some(packet) = flv::video_frame_track(
            len,
            encoded.keyframe,
            pts_ms as u32,
            0,
            hevc,
            self.track,
            |dst| {
                dst.extend_from_slice(&encoded.avcc);
                true
            },
        ) else {
            self.failed.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        (self.sink)(packet);
        self.encoded.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Drena la cola de Vulkan Video antes de soltar la sesión. Sin este flush
    /// los últimos frames quedarían dentro del codificador al cerrar grabación.
    pub fn flush(&self) {
        let outputs = {
            let mut backend = self.encoder.lock();
            match &mut *backend {
                LinuxEncoderBackend::VulkanVideo(encoder) => match encoder.flush() {
                    Ok(frames) => vulkan_outputs(frames),
                    Err(error) => {
                        log::warn!("vídeo Linux: no se pudo vaciar Vulkan Video: {error}");
                        Vec::new()
                    }
                },
                _ => Vec::new(),
            }
        };
        for output in outputs {
            self.emit_encoded(output.encoded, output.pts_ms);
        }
    }

    pub fn frames_encoded(&self) -> u64 {
        self.encoded.load(Ordering::Relaxed)
    }

    pub fn frames_failed(&self) -> u64 {
        self.failed.load(Ordering::Relaxed)
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        self.flush();
    }
}
