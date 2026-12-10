//! Captura de dispositivos en Linux.
//!
//! Esta es la capa de compatibilidad inicial: enumera cámaras V4L2 cuando existen
//! y deja los puntos de arranque con la misma API que macOS. Las implementaciones
//! PipeWire/xdg-desktop-portal, V4L2 y PulseAudio/PipeWire viven en
//! `crates/platform` conforme se van completando.

use super::audio::AudioInput;
use super::capture::FrameSlot;
use crate::config::VideoSettings;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayInfo {
    pub id: u32,
    pub uuid: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShareableContent {
    pub displays: Vec<DisplayInfo>,
    pub windows: Vec<WindowInfo>,
}

/// En Linux el permiso lo concede xdg-desktop-portal en cada sesión; no hay un
/// ajuste persistente que se pueda consultar antes de pedir la captura.
pub fn screen_permission() -> bool {
    true
}

pub fn request_screen_permission() -> bool {
    true
}

/// Enumera lo que X11 permite leer directamente. En Wayland la enumeración
/// privilegiada no existe sin consentimiento: el portal la solicita al iniciar.
pub fn list_shareable() -> ShareableContent {
    if wayland_session() {
        // Wayland no permite enumerar pantallas/ventanas sin consentimiento: el
        // portal muestra su selector al arrancar la captura.
        return ShareableContent::default();
    }
    let mut content = ShareableContent::default();
    if let Ok(displays) = platform::x11::displays() {
        content.displays = displays
            .into_iter()
            .map(|display| DisplayInfo {
                id: display.id,
                uuid: display.name.clone(),
                width: display.width,
                height: display.height,
            })
            .collect();
    }
    if let Ok(windows) = platform::x11::windows() {
        content.windows = windows
            .into_iter()
            .map(|window| WindowInfo {
                id: window.id,
                title: window.title,
                app: window.app,
                width: window.width,
                height: window.height,
            })
            .collect();
    }
    content
}

pub fn display_names() -> HashMap<u32, String> {
    if wayland_session() {
        return HashMap::new();
    }
    platform::x11::displays()
        .unwrap_or_default()
        .into_iter()
        .map(|display| (display.id, display.name))
        .collect()
}

pub fn main_display_id() -> u32 {
    if wayland_session() {
        return 0;
    }
    platform::x11::displays()
        .unwrap_or_default()
        .into_iter()
        .find(|display| display.primary)
        .or_else(|| platform::x11::displays().unwrap_or_default().into_iter().next())
        .map(|display| display.id)
        .unwrap_or(0)
}

fn wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind.eq_ignore_ascii_case("wayland"))
}

fn video_device_name(path: &std::path::Path) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("video").to_string();
    if let Some(index) = name.strip_prefix("video") {
        let sys = format!("/sys/class/video4linux/{name}/name");
        if let Ok(label) = std::fs::read_to_string(sys) {
            let label = label.trim();
            if !label.is_empty() {
                return format!("{label} (/dev/video{index})");
            }
        }
    }
    format!("Cámara {name}")
}

pub fn list_cameras() -> Vec<DeviceInfo> {
    let mut devices: Vec<_> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            if !name.starts_with("video") || !name[5..].chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let path = entry.path();
            Some(DeviceInfo { id: path.to_string_lossy().to_string(), name: video_device_name(&path) })
        })
        .collect();
    devices.sort_by(|a, b| a.id.cmp(&b.id));
    devices
}

/// La enumeración de micrófonos llegará con el backend PipeWire/PulseAudio.
pub fn list_microphones() -> Vec<DeviceInfo> {
    platform::mic::input_devices().into_iter().map(|device| DeviceInfo { id: device.id, name: device.name }).collect()
}

pub fn default_microphone() -> Option<DeviceInfo> {
    list_microphones().into_iter().next()
}

/// En Linux no existe el uniqueID USB de CoreAudio. Se conserva la heurística
/// para perfiles importados de OBS/macOS.
pub fn name_from_unique_id(id: &str) -> Option<String> {
    let mut parts = id.split(':');
    if parts.next()? != "AppleUSBAudioEngine" {
        return None;
    }
    let product = parts.nth(1)?.trim();
    (!product.is_empty()).then(|| product.to_string())
}

#[derive(Clone, Debug)]
pub enum ScreenTarget {
    Display { display: super::capture::DisplayRef, cursor: bool },
    Window(u32),
    SystemAudio,
}

/// Ciclo de vida de una captura de pantalla/ventana o audio del sistema.
/// Los backends viven en `platform` y se detienen al soltar esta estructura.
enum VideoCapture {
    Portal(platform::pipewire::PortalCapture),
    X11(platform::x11::X11Capture),
}

pub struct ScreenCapture {
    target: ScreenTarget,
    _system_audio: Option<platform::mic::MicCapture>,
    _video: Option<VideoCapture>,
}

impl ScreenCapture {
    pub fn start(
        target: ScreenTarget,
        slot: Option<Arc<FrameSlot>>,
        audio: Option<Arc<AudioInput>>,
        _video: &VideoSettings,
        active: Option<Arc<AtomicBool>>,
    ) -> Self {
        let system_audio = if matches!(target, ScreenTarget::SystemAudio) {
            audio.and_then(|input| {
                let id = platform::mic::default_monitor_id();
                let input_cb = input.clone();
                platform::mic::MicCapture::start(id.as_deref(), move |samples, channels, rate| {
                    if channels == 0 || samples.is_empty() {
                        return;
                    }
                    if rate == 48_000 {
                        input_cb.push_interleaved(samples, channels, None);
                    } else {
                        let frames = samples.len() / channels;
                        input_cb.push_resampled(frames, rate, None, |i| {
                            if channels == 1 { [samples[i]; 2] } else { [samples[i * channels], samples[i * channels + 1]] }
                        });
                    }
                })
                .map_err(|error| log::warn!("No se pudo capturar el audio del sistema Linux: {error}"))
                .ok()
            })
        } else {
            None
        };
        let video = if matches!(target, ScreenTarget::SystemAudio) {
            None
        } else {
            slot.and_then(|slot| {
                let cursor = matches!(target, ScreenTarget::Display { cursor: true, .. });
                let active = active.clone();
                let publish = move |frame| {
                    if active.as_ref().is_none_or(|active| active.load(std::sync::atomic::Ordering::Acquire)) {
                        slot.publish(frame);
                    }
                };
                if wayland_session() {
                    Some(VideoCapture::Portal(platform::pipewire::PortalCapture::start(cursor, publish)))
                } else {
                    let x11_target = match &target {
                        ScreenTarget::Display { display, .. } => {
                            let displays = platform::x11::displays().unwrap_or_default();
                            let id = display.resolve(displays.iter().map(|display| display.id), |id| {
                                displays.iter().find(|display| display.id == id).map(|display| display.name.clone()).unwrap_or_default()
                            })?;
                            platform::x11::X11Target::Display(id)
                        }
                        ScreenTarget::Window(id) => platform::x11::X11Target::Window(*id),
                        ScreenTarget::SystemAudio => return None,
                    };
                    platform::x11::X11Capture::start(x11_target, cursor, _video.fps, publish)
                        .map_err(|error| log::warn!("No se pudo iniciar la captura X11: {error}"))
                        .ok()
                        .map(VideoCapture::X11)
                }
            })
        };
        Self { target, _system_audio: system_audio, _video: video }
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        log::debug!("Captura Linux {:?} detenida", self.target);
    }
}

pub struct AvCapture {
    video: bool,
    wanted: Option<String>,
    _camera: Option<platform::v4l2::CameraCapture>,
    _mic: Option<platform::mic::MicCapture>,
}

impl AvCapture {
    pub fn camera(device_id: &str, slot: Arc<FrameSlot>, _canvas: (u32, u32), active: Arc<AtomicBool>) -> Self {
        let wanted = Some(device_id.to_string()).filter(|s| !s.is_empty());
        let path = wanted.clone().unwrap_or_default();
        let callback_slot = slot.clone();
        let camera = match platform::v4l2::CameraCapture::start(&path, move |frame| {
            if active.load(std::sync::atomic::Ordering::Acquire) {
                callback_slot.publish(frame);
            }
        }) {
            Ok(camera) => Some(camera),
            Err(error) => {
                log::warn!("No se pudo iniciar la cámara {}: {error}", if path.is_empty() { "predeterminada" } else { &path });
                None
            }
        };
        Self { video: true, wanted, _camera: camera, _mic: None }
    }

    pub fn microphone(device_id: Option<&str>, input: Arc<AudioInput>) -> Self {
        let mic_input = input.clone();
        let mic = match platform::mic::MicCapture::start(device_id, move |samples, channels, rate| {
            if channels == 0 || samples.is_empty() {
                return;
            }
            if rate == 48_000 {
                mic_input.push_interleaved(samples, channels, None);
            } else {
                let frames = samples.len() / channels;
                mic_input.push_resampled(frames, rate, None, |i| {
                    if channels == 1 {
                        [samples[i]; 2]
                    } else {
                        [samples[i * channels], samples[i * channels + 1]]
                    }
                });
            }
        }) {
            Ok(mic) => Some(mic),
            Err(error) => {
                log::warn!("No se pudo iniciar el micrófono Linux: {error}");
                None
            }
        };
        Self { video: false, wanted: device_id.map(str::to_string), _camera: None, _mic: mic }
    }

    pub fn needs_restart(&self, _follow_default: bool) -> bool {
        false
    }

    pub fn is_camera(&self) -> bool {
        self.video
    }

    #[allow(dead_code)]
    fn wanted(&self) -> Option<&str> {
        self.wanted.as_deref()
    }
}
