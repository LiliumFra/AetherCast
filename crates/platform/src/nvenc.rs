//! H.264 por hardware NVIDIA (NVENC) en Linux.
//!
//! Es el primer backend hardware disponible mientras se completa el camino
//! multi-vendor de Vulkan Video. `rusty_nvenc` carga `libnvidia-encode` en
//! tiempo de ejecución: en máquinas sin NVIDIA la creación falla de forma
//! explícita y el engine usa el fallback OpenH264.

use crate::cv::{PixelBuffer, PIXEL_FORMAT_NV12_FULL_RANGE, PIXEL_FORMAT_NV12_VIDEO_RANGE};
use crate::h264::{avc_config, EncodedFrame};
use rusty_nvenc::{Bitrate, Config, Encoder, Frame, Preset, Profile, RateControl, Tuning};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NvencH264Profile {
    Baseline,
    Main,
    High,
}

pub struct NvencH264Encoder {
    encoder: Encoder,
    width: usize,
    height: usize,
    fps: u32,
    abr: bool,
    frame_index: u64,
    config_sent: bool,
}

impl NvencH264Encoder {
    pub fn new(
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        keyframe_sec: u32,
        profile: NvencH264Profile,
        abr: bool,
        real_time: bool,
    ) -> Result<Self, String> {
        if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
            return Err(format!("resolución NVENC no admitida: {width}x{height}"));
        }
        let fps = fps.max(1);
        let mut config = Config::h264(width, height);
        config.frame_rate = (fps, 1);
        config.preset = if real_time { Preset::P1 } else { Preset::P4 };
        config.tuning = if real_time {
            Tuning::UltraLowLatency
        } else {
            Tuning::LowLatency
        };
        config.profile = match profile {
            NvencH264Profile::Baseline => Profile::H264Baseline,
            NvencH264Profile::Main => Profile::H264Main,
            NvencH264Profile::High => Profile::H264High,
        };
        config.rate_control = rate_control(bitrate_kbps, fps, abr);
        // El reloj de keyframes del engine decide cada IDR. Un GOP infinito evita
        // IDR extra del driver entre destinos con distinta suerte de congestión.
        config.gop_length = Some(Config::INFINITE_GOP);
        let _ = keyframe_sec;
        config.b_frames = Some(0);
        config.zero_reorder_delay = Some(true);
        config.output_delay = Some(0);
        let encoder = Encoder::new(&config).map_err(|error| error.to_string())?;
        Ok(Self {
            encoder,
            width: width as usize,
            height: height as usize,
            fps,
            abr,
            frame_index: 0,
            config_sent: false,
        })
    }

    pub fn set_bitrate(&mut self, kbps: u32) -> bool {
        self.encoder
            .reconfigure(rate_control(kbps, self.fps, self.abr))
            .is_ok()
    }

    pub fn encode_nv12(
        &mut self,
        frame: &PixelBuffer,
        force_keyframe: bool,
    ) -> Result<EncodedFrame, String> {
        if frame.width() != self.width || frame.height() != self.height || !frame.is_planar() {
            return Err("el frame no es NV12 del tamaño configurado".into());
        }
        if !matches!(
            frame.pixel_format(),
            PIXEL_FORMAT_NV12_VIDEO_RANGE | PIXEL_FORMAT_NV12_FULL_RANGE
        ) {
            return Err("formato de frame no admitido".into());
        }
        let lock = frame.lock_read().ok_or("frame bloqueado")?;
        let y_plane = lock.plane(0).ok_or("sin plano Y")?;
        let uv_plane = lock.plane(1).ok_or("sin plano UV")?;
        if y_plane.stride < self.width || uv_plane.stride < self.width {
            return Err("strides NV12 demasiado cortos".into());
        }
        let index = self.frame_index;
        self.frame_index += 1;
        let input = Frame {
            y: y_plane.data,
            y_stride: y_plane.stride,
            uv: uv_plane.data,
            uv_stride: uv_plane.stride,
            pts: index,
            duration: 0,
            force_keyframe,
        };
        let packet = self
            .encoder
            .encode(&input)
            .map_err(|error| error.to_string())?;
        drop(lock);
        let Some(packet) = packet else {
            return Ok(EncodedFrame {
                avcc: Vec::new(),
                keyframe: false,
                config: None,
            });
        };
        let mut avcc = Vec::with_capacity(packet.data.len());
        let mut sps = None;
        let mut pps = None;
        let mut keyframe = packet.keyframe;
        for nal in annexb_nals(&packet.data) {
            if nal.len() < 2 {
                continue;
            }
            match nal[0] & 0x1F {
                7 => sps = Some(nal.to_vec()),
                8 => pps = Some(nal.to_vec()),
                5 => {
                    keyframe = true;
                    push_avcc_nal(&mut avcc, nal);
                }
                _ => push_avcc_nal(&mut avcc, nal),
            }
        }
        let config = match (sps, pps, self.config_sent) {
            (Some(sps), Some(pps), false) => {
                self.config_sent = true;
                Some(avc_config(&sps, &pps))
            }
            _ => None,
        };
        Ok(EncodedFrame {
            avcc,
            keyframe,
            config,
        })
    }
}

fn rate_control(kbps: u32, fps: u32, abr: bool) -> RateControl {
    let bits = kbps.clamp(100, 500_000).saturating_mul(1000);
    if abr {
        // ABR de la app: media objetivo con margen de pico. NVENC lo implementa
        // como VBR; CBR sigue siendo el modo recomendado para directo.
        RateControl::vbr(bits, bits.saturating_mul(2))
    } else {
        let mut bitrate = Bitrate::new(bits);
        bitrate.vbv_buffer_size = bitrate.one_frame_vbv((fps.max(1), 1));
        RateControl::Cbr(bitrate)
    }
}

fn push_avcc_nal(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
    out.extend_from_slice(nal);
}

fn annexb_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if i + 4 <= data.len() && data[i..].starts_with(&[0, 0, 0, 1]) {
            starts.push((i, 4));
            i += 4;
        } else if data[i..].starts_with(&[0, 0, 1]) {
            starts.push((i, 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .filter_map(|(index, &(start, prefix))| {
            let payload = start + prefix;
            let end = starts
                .get(index + 1)
                .map(|(end, _)| *end)
                .unwrap_or(data.len());
            (payload < end).then_some(&data[payload..end])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cv::{BufferPool, ColorMatrix, PIXEL_FORMAT_NV12_VIDEO_RANGE};

    #[test]
    fn nvenc_encodes_h264_when_nvidia_is_available() {
        let mut encoder = match NvencH264Encoder::new(
            320,
            240,
            30,
            1_000,
            2,
            NvencH264Profile::High,
            false,
            true,
        ) {
            Ok(encoder) => encoder,
            Err(error) => {
                eprintln!("NVENC no disponible; se omite la prueba hardware: {error}");
                return;
            }
        };
        let pool =
            BufferPool::new(320, 240, PIXEL_FORMAT_NV12_VIDEO_RANGE, ColorMatrix::Bt709).unwrap();
        let mut first = None;
        for index in 0..4 {
            let mut frame = pool.next_mut().unwrap();
            {
                let mut lock = frame.lock().unwrap();
                let mut y = lock.plane_mut(0).unwrap();
                for row in 0..240 {
                    for x in 0..320 {
                        y.data[row * y.stride + x] = ((x + index * 20) / 2) as u8;
                    }
                }
            }
            let frame = frame.into_shared();
            let encoded = encoder.encode_nv12(&frame, index == 0).unwrap();
            if index == 0 {
                first = Some(encoded);
            }
        }
        let first = first.unwrap();
        assert!(first.keyframe);
        assert!(!first.avcc.is_empty());
        assert!(first.config.is_some());
    }

    #[test]
    fn annexb_parser_uses_the_full_start_code_as_separator() {
        let stream = [0, 0, 0, 1, 7, 10, 0, 0, 0, 1, 8, 20, 0, 0, 1, 5, 30];
        let nals = annexb_nals(&stream);
        assert_eq!(nals, vec![&[7, 10][..], &[8, 20][..], &[5, 30][..]]);
    }
}
