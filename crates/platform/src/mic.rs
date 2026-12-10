//! Entrada de micrófono en Linux.
//!
//! Usa CPAL con PulseAudio cuando está disponible y ALSA como respaldo.
//! (PipeWire expone normalmente sus fuentes a través del plugin PulseAudio.)
//! CPAL oculta los detalles de cada backend; el resto de la aplicación recibe
//! muestras f32 intercaladas junto con canales y frecuencia para remuestrear si
//! el dispositivo no trabaja a 48 kHz.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, Host, Sample, SampleFormat, SizedSample, Stream, SupportedStreamConfig};

pub struct InputDeviceInfo {
    pub id: String,
    pub name: String,
}

fn host() -> Result<Host, String> {
    let available = cpal::available_hosts();
    if available.contains(&cpal::HostId::PulseAudio) {
        if let Ok(host) = cpal::host_from_id(cpal::HostId::PulseAudio) {
            return Ok(host);
        }
    }
    Ok(cpal::default_host())
}

pub fn input_devices() -> Vec<InputDeviceInfo> {
    let Ok(host) = host() else { return Vec::new() };
    let Ok(devices) = host.input_devices() else { return Vec::new() };
    devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| id.clone());
            Some(InputDeviceInfo { id, name })
        })
        .collect()
}

/// Primer origen monitor expuesto por PulseAudio/PipeWire; representa la
/// salida de audio del sistema para `system audio`.
pub fn default_monitor_id() -> Option<String> {
    input_devices()
        .into_iter()
        .find(|device| device.name.to_ascii_lowercase().contains("monitor") || device.id.to_ascii_lowercase().contains("monitor"))
        .map(|device| device.id)
}

fn find_device(host: &Host, wanted: Option<&str>) -> Result<Device, String> {
    if let Some(wanted) = wanted.filter(|id| !id.is_empty()) {
        if let Ok(mut devices) = host.input_devices() {
            if let Some(device) = devices.find(|device| device.id().is_ok_and(|id| id.to_string() == wanted)) {
                return Ok(device);
            }
        }
        return Err(format!("micrófono no encontrado: {wanted}"));
    }
    host.default_input_device().ok_or_else(|| "no hay micrófono predeterminado".to_string())
}

fn build_typed<T>(
    device: &Device,
    config: SupportedStreamConfig,
    mut on_samples: impl FnMut(&[f32], usize, u32) + Send + 'static,
) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels() as usize;
    let rate = config.sample_rate();
    let err = |error| log::warn!("Micrófono: {error}");
    let mut scratch = Vec::new();
    device
        .build_input_stream::<T, _, _>(
            config.into(),
            move |data: &[T], _| {
                scratch.clear();
                scratch.extend(data.iter().map(|sample| f32::from_sample(*sample)));
                on_samples(&scratch, channels, rate);
            },
            err,
            None,
        )
        .map_err(|error| error.to_string())
}

pub struct MicCapture {
    stream: Stream,
}

impl MicCapture {
    pub fn start(device_id: Option<&str>, on_samples: impl FnMut(&[f32], usize, u32) + Send + 'static) -> Result<Self, String> {
        let host = host()?;
        let device = find_device(&host, device_id)?;
        let config = device.default_input_config().map_err(|error| error.to_string())?;
        let format = config.sample_format();
        let stream = match format {
            SampleFormat::I8 => build_typed::<i8>(&device, config, on_samples),
            SampleFormat::I16 => build_typed::<i16>(&device, config, on_samples),
            SampleFormat::I24 => build_typed::<cpal::I24>(&device, config, on_samples),
            SampleFormat::I32 => build_typed::<i32>(&device, config, on_samples),
            SampleFormat::U8 => build_typed::<u8>(&device, config, on_samples),
            SampleFormat::U16 => build_typed::<u16>(&device, config, on_samples),
            SampleFormat::U24 => build_typed::<cpal::U24>(&device, config, on_samples),
            SampleFormat::U32 => build_typed::<u32>(&device, config, on_samples),
            SampleFormat::F32 => build_typed::<f32>(&device, config, on_samples),
            SampleFormat::F64 => build_typed::<f64>(&device, config, on_samples),
            other => return Err(format!("formato de micrófono no admitido: {other}")),
        }?;
        stream.play().map_err(|error| error.to_string())?;
        Ok(Self { stream })
    }
}

impl Drop for MicCapture {
    fn drop(&mut self) {
        let _ = self.stream.pause();
    }
}
