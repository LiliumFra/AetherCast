// SPDX-License-Identifier: GPL-3.0-only
//! Experimental H.264/AAC MP4 recording from tightly packed NV12 and PCM16.
//! No GPU or live RTMP encoding claims: the sink writer owns the codec/muxer.
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::core::{Error, Result, GUID, PCWSTR};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use crate::audio::Apartment;

pub(crate) struct MediaRuntime {
    _apartment: Apartment,
}
impl MediaRuntime {
    pub(crate) fn new() -> Result<Self> {
        let apartment = Apartment::enter()?;
        // SAFETY: initialized COM apartment; one startup balanced by Drop.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL)? };
        Ok(Self { _apartment: apartment })
    }
}
impl Drop for MediaRuntime {
    fn drop(&mut self) {
        // SAFETY: startup succeeded; all MF objects owned by the recorder have dropped.
        let _ = unsafe { MFShutdown() };
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VideoSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate: u32,
    /// Permit hardware transforms; this is not proof one was selected.
    pub allow_hardware: bool,
}
impl VideoSettings {
    pub fn frame_bytes(self) -> Result<u32> {
        if !(16..=7680).contains(&self.width) || !(16..=4320).contains(&self.height)
            || self.width % 2 != 0 || self.height % 2 != 0
            || !(1..=120).contains(&self.fps) || !(1..=200_000_000).contains(&self.bitrate) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        self.width.checked_mul(self.height).and_then(|n| n.checked_mul(3)).map(|n| n / 2)
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))
    }
    pub(crate) fn boundary(self, index: u64) -> Result<i64> {
        i64::try_from(u128::from(index) * 10_000_000 / u128::from(self.fps))
            .map_err(|_| Error::from_hresult(E_INVALIDARG))
    }
}

pub(crate) fn media_type(settings: VideoSettings, subtype: &GUID, encoded: bool) -> Result<IMFMediaType> {
    // SAFETY: caller has initialized MF. Attribute keys and values are valid,
    // and the media type is an owned COM interface.
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        media.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(settings.width) << 32) | u64::from(settings.height))?;
        media.SetUINT64(&MF_MT_FRAME_RATE, (u64::from(settings.fps) << 32) | 1)?;
        media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1)?;
        media.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        media.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        if encoded {
            media.SetUINT32(&MF_MT_AVG_BITRATE, settings.bitrate)?;
        } else {
            media.SetUINT32(&MF_MT_DEFAULT_STRIDE, settings.width)?;
            media.SetUINT32(&MF_MT_SAMPLE_SIZE, settings.frame_bytes()?)?;
            media.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
            media.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        }
        Ok(media)
    }
}

pub(crate) struct BufferLock<'a> {
    pub(crate) buffer: &'a IMFMediaBuffer,
    pub(crate) active: bool,
}
impl BufferLock<'_> {
    pub(crate) fn unlock(mut self) -> Result<()> {
        self.active = false;
        // SAFETY: corresponds to one successful Lock.
        unsafe { self.buffer.Unlock() }
    }
}
impl Drop for BufferLock<'_> {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: the lock is live and has not been unlocked.
            let _ = unsafe { self.buffer.Unlock() };
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AudioSettings {
    pub sample_rate: u32,
    pub channels: u32,
    /// AAC bitrate in bytes/sec; 16000 = 128 kbit/sec.
    pub bytes_per_second: u32,
}

impl AudioSettings {
    fn validate(self) -> Result<()> {
        if ![44_100, 48_000].contains(&self.sample_rate)
            || ![1, 2].contains(&self.channels)
            || ![12_000, 16_000, 20_000, 24_000].contains(&self.bytes_per_second) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        Ok(())
    }
    pub(crate) fn boundary(self, frames: u64) -> Result<i64> {
        i64::try_from(u128::from(frames) * 10_000_000 / u128::from(self.sample_rate))
            .map_err(|_| Error::from_hresult(E_INVALIDARG))
    }
}

pub(crate) fn audio_type(settings: AudioSettings, encoded: bool) -> Result<IMFMediaType> {
    settings.validate()?;
    // SAFETY: MF initialized by recorder; valid attribute identifiers and values.
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        media.SetGUID(&MF_MT_SUBTYPE, if encoded { &MFAudioFormat_AAC } else { &MFAudioFormat_PCM })?;
        media.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, settings.channels)?;
        media.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, settings.sample_rate)?;
        media.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        if encoded {
            media.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, settings.bytes_per_second)?;
            media.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            media.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
        } else {
            let align = settings.channels * 2;
            media.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, align)?;
            media.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, align * settings.sample_rate)?;
            media.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        }
        Ok(media)
    }
}

pub(crate) fn create_sample(data: &[u8], start: i64, duration: i64) -> Result<IMFSample> {
        let length = u32::try_from(data.len()).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        if length == 0 || duration <= 0 { return Err(Error::from_hresult(E_INVALIDARG)); }
        // SAFETY: MF runtime and writer are alive; buffer capacity is validated
        // below before copying. Sample retains its own reference to the buffer.
        let sample = unsafe {
            let buffer = MFCreateMemoryBuffer(length)?;
            let mut ptr = std::ptr::null_mut();
            let mut capacity = 0u32;
            buffer.Lock(&mut ptr, Some(&mut capacity), None)?;
            let lock = BufferLock { buffer: &buffer, active: true };
            if ptr.is_null() || capacity < length { return Err(Error::from_hresult(E_POINTER)); }
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            lock.unlock()?;
            buffer.SetCurrentLength(length)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(start)?;
            sample.SetSampleDuration(duration)?;
            sample
        };

        Ok(sample)

}

struct AudioStream {
    stream: u32,
    settings: AudioSettings,
    frames: u64,
}

/// MP4 writer with optional AAC audio. Call finish explicitly; a dropped unfinished writer
/// may leave a truncated file. The caller chooses the output path.
pub struct Mp4Recorder {
    writer: IMFSinkWriter,
    stream: u32,
    settings: VideoSettings,
    frame_bytes: u32,
    next_index: u64,
    failed: bool,
    audio: Option<AudioStream>,
    _runtime: MediaRuntime,
}
impl Mp4Recorder {
    /// Creates a new recording. Refuses existing paths (not an atomic
    /// cross-process reservation; use a private directory for untrusted paths).
    pub fn create(path: &Path, settings: VideoSettings) -> Result<Self> {
        Self::create_with_audio(path, settings, None)
    }

    /// Optional interleaved PCM16 input, encoded to AAC-LC by Media Foundation.
    pub fn create_with_audio(path: &Path, settings: VideoSettings, audio: Option<AudioSettings>) -> Result<Self> {
        if let Some(audio) = audio { audio.validate()?; }
        let frame_bytes = settings.frame_bytes()?;
        if path.extension().and_then(|x| x.to_str()).is_none_or(|x| !x.eq_ignore_ascii_case("mp4"))
            || path.try_exists().map_err(|_| Error::from_hresult(E_INVALIDARG))? {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.is_empty() || wide.contains(&0) { return Err(Error::from_hresult(E_INVALIDARG)); }
        let wide: Vec<u16> = wide.into_iter().chain(Some(0)).collect();
        let runtime = MediaRuntime::new()?;
        // SAFETY: MF is initialized; all attribute objects and the terminated
        // path remain alive for the calls. No callback is registered.
        let (writer, stream, audio) = unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.ok_or_else(|| Error::from_hresult(E_POINTER))?;
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(settings.allow_hardware))?;
            let writer = MFCreateSinkWriterFromURL(PCWSTR(wide.as_ptr()), None::<&IMFByteStream>, &attributes)?;
            let output = media_type(settings, &MFVideoFormat_H264, true)?;
            let stream = writer.AddStream(&output)?;
            let input = media_type(settings, &MFVideoFormat_NV12, false)?;
            writer.SetInputMediaType(stream, &input, None::<&IMFAttributes>)?;
            let audio = if let Some(settings) = audio {
                let stream = writer.AddStream(&audio_type(settings, true)?)?;
                writer.SetInputMediaType(stream, &audio_type(settings, false)?, None::<&IMFAttributes>)?;
                Some(AudioStream { stream, settings, frames: 0 })
            } else { None };
            writer.BeginWriting()?;
            (writer, stream, audio)
        };
        Ok(Self { writer, stream, settings, frame_bytes, next_index: 0, failed: false, audio, _runtime: runtime })
    }

    /// Submit one complete, tightly packed NV12 frame at the configured rate.
    /// Timestamps are derived from the frame index, avoiding cumulative drift.
    pub fn write_nv12(&mut self, data: &[u8]) -> Result<()> {
        if self.failed || data.len() != self.frame_bytes as usize {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let next = self.next_index.checked_add(1).ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let start = self.settings.boundary(self.next_index)?;
        let end = self.settings.boundary(next)?;
        let sample = create_sample(data, start, end - start)?;
        // SAFETY: writer is in writing state and sample matches its input media type.
        if let Err(error) = unsafe { self.writer.WriteSample(self.stream, &sample) } {
            self.failed = true;
            return Err(error);
        }
        self.next_index = next;
        Ok(())
    }

    /// Write PCM16 little-endian interleaved audio; the caller supplies a
    /// contiguous, aligned timeline starting at zero, at the selected rate.
    pub fn write_pcm16(&mut self, data: &[u8]) -> Result<()> {
        if self.failed { return Err(Error::from_hresult(E_INVALIDARG)); }
        let audio = self.audio.as_mut().ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let align = (audio.settings.channels * 2) as usize;
        if data.is_empty() || data.len() % align != 0 { return Err(Error::from_hresult(E_INVALIDARG)); }
        let frames = u64::try_from(data.len() / align).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        let next = audio.frames.checked_add(frames).ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let start = audio.settings.boundary(audio.frames)?;
        let end = audio.settings.boundary(next)?;
        let sample = create_sample(data, start, end - start)?;
        // SAFETY: live writer and PCM sample matching the selected audio stream.
        if let Err(error) = unsafe { self.writer.WriteSample(audio.stream, &sample) } {
            self.failed = true;
            return Err(error);
        }
        audio.frames = next;
        Ok(())
    }

    pub fn audio_frames_written(&self) -> u64 { self.audio.as_ref().map_or(0, |a| a.frames) }

    pub fn frames_written(&self) -> u64 { self.next_index }

    /// Finalize the MP4 container. Errors propagate; no success on Drop.
    pub fn finish(self) -> Result<()> {
        // SAFETY: owned writer is live; consuming self prevents a second finalization.
        unsafe { self.writer.Finalize()? };
        if self.failed || self.next_index == 0 || self.audio.as_ref().is_some_and(|a| a.frames == 0) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nv12_size_and_frame_timestamps_are_exact() {
        let settings = VideoSettings { width: 1920, height: 1080, fps: 60, bitrate: 6_000_000, allow_hardware: false };
        assert_eq!(settings.frame_bytes().unwrap(), 3_110_400);
        assert_eq!(settings.boundary(60).unwrap(), 10_000_000);
        assert_eq!(settings.boundary(60 * 86_400).unwrap(), 864_000_000_000);
        for (width,height,fps) in [(0,1080,60),(1919,1080,60),(1920,1079,60),(1920,1080,0),(1920,1080,121)] {
            assert!((VideoSettings { width,height,fps,..settings }).frame_bytes().is_err());
        }
    }

    #[test]
    fn native_h264_mp4_round_trip_decodes_all_frames() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("aethercast-test-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _cleanup = Cleanup(dir.clone());
        let path = dir.join("round-trip.mp4");
        let settings = VideoSettings { width: 320, height: 240, fps: 30, bitrate: 500_000, allow_hardware: false };
        let mut frame = vec![128; settings.frame_bytes().unwrap() as usize];
        let mut recorder = Mp4Recorder::create(&path, settings).expect("initialize H264 sink writer");
        assert!(recorder.write_nv12(&[]).is_err());
        assert_eq!(recorder.frames_written(), 0);
        for i in 0..30u8 {
            frame[..320 * 240].fill(32 + i * 4);
            recorder.write_nv12(&frame).expect("encode frame");
        }
        assert_eq!(recorder.frames_written(), 30);
        recorder.finish().expect("finalize MP4");

        let _runtime = MediaRuntime::new().unwrap();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: MF is initialized; path and output slots are valid and
        // reader and all returned samples drop before runtime shutdown.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()), None::<&IMFAttributes>).unwrap();
            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let native = reader.GetNativeMediaType(stream, 0).unwrap();
            assert_eq!(native.GetGUID(&MF_MT_SUBTYPE).unwrap(), MFVideoFormat_H264);
            let decoded = MFCreateMediaType().unwrap();
            decoded.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
            decoded.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12).unwrap();
            reader.SetCurrentMediaType(stream, None, &decoded).unwrap();
            let mut count = 0;
            let mut eos = false;
            for _ in 0..128 {
                let mut flags = 0;
                let mut sample = None;
                reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample)).unwrap();
                assert_eq!(flags & MF_SOURCE_READERF_ERROR.0 as u32, 0);
                if let Some(sample) = sample {
                    assert!(sample.GetTotalLength().unwrap() >= settings.frame_bytes().unwrap());
                    count += 1;
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    eos = true;
                    break;
                }
            }
            assert!(eos, "reader did not reach end of stream");
            assert_eq!(count, 30, "decoded frame count");
        }
    }

    #[test]
    fn native_mp4_contains_h264_and_aac_streams() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("aethercast-av-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _cleanup = Cleanup(dir.clone());
        let path = dir.join("av.mp4");
        let video = VideoSettings {width:320,height:240,fps:30,bitrate:500_000,allow_hardware:false};
        let audio = AudioSettings {sample_rate:48_000,channels:2,bytes_per_second:16_000};
        let mut recorder = Mp4Recorder::create_with_audio(&path,video,Some(audio)).unwrap();
        let frame = vec![128;video.frame_bytes().unwrap() as usize];
        // A non-silent stereo tone exercises real AAC encoding, not only metadata.
        let mut pcm = Vec::with_capacity(1600*4);
        assert!(recorder.write_pcm16(&[0;3]).is_err());
        for index in 0..30 {
            recorder.write_nv12(&frame).unwrap();
            pcm.clear();
            for i in 0..1600 {
                let phase = f64::from(index*1600+i)*440.0*std::f64::consts::TAU/48_000.0;
                let value = (phase.sin()*4096.0) as i16;
                pcm.extend_from_slice(&value.to_le_bytes());
                pcm.extend_from_slice(&value.to_le_bytes());
            }
            recorder.write_pcm16(&pcm).unwrap();
        }
        assert_eq!(recorder.frames_written(),30);
        assert_eq!(recorder.audio_frames_written(),48_000);
        recorder.finish().unwrap();

        let _runtime = MediaRuntime::new().unwrap();
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: runtime is active, URL terminated and COM objects remain
        // alive throughout the synchronous source-reader calls.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(PCWSTR(wide.as_ptr()),None::<&IMFAttributes>).unwrap();
            let video_stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let audio_stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            assert_eq!(reader.GetNativeMediaType(video_stream,0).unwrap().GetGUID(&MF_MT_SUBTYPE).unwrap(), MFVideoFormat_H264);
            assert_eq!(reader.GetNativeMediaType(audio_stream,0).unwrap().GetGUID(&MF_MT_SUBTYPE).unwrap(), MFAudioFormat_AAC);
            let pcm_type = audio_type(audio,false).unwrap();
            reader.SetCurrentMediaType(audio_stream,None,&pcm_type).unwrap();
            let mut decoded_bytes = 0u64;
            let mut eos = false;
            for _ in 0..256 {
                let mut flags = 0;
                let mut sample = None;
                reader.ReadSample(audio_stream,0,None,Some(&mut flags),None,Some(&mut sample)).unwrap();
                assert_eq!(flags & MF_SOURCE_READERF_ERROR.0 as u32,0);
                if let Some(sample) = sample {
                    decoded_bytes += u64::from(sample.GetTotalLength().unwrap());
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 { eos=true; break; }
            }
            assert!(eos,"AAC decoder did not reach EOS");
            // Allow encoder priming and padding: compare within two AAC frames.
            assert!(decoded_bytes.abs_diff(48_000*4) <= 2*1024*4,
                "unexpected PCM byte count: {decoded_bytes}");
        }
    }
}
