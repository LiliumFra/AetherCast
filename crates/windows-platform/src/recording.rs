// SPDX-License-Identifier: GPL-3.0-only
//! Experimental local H.264/MP4 recording from tightly packed NV12 frames.
//! No GPU or live RTMP encoding claims: the sink writer owns the codec/muxer.
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::core::{Error, Result, GUID, PCWSTR};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use crate::audio::Apartment;

struct MediaRuntime {
    _apartment: Apartment,
}
impl MediaRuntime {
    fn new() -> Result<Self> {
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
    fn boundary(self, index: u64) -> Result<i64> {
        i64::try_from(u128::from(index) * 10_000_000 / u128::from(self.fps))
            .map_err(|_| Error::from_hresult(E_INVALIDARG))
    }
}

fn media_type(settings: VideoSettings, subtype: &GUID, encoded: bool) -> Result<IMFMediaType> {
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

struct BufferLock<'a> {
    buffer: &'a IMFMediaBuffer,
    active: bool,
}
impl BufferLock<'_> {
    fn unlock(mut self) -> Result<()> {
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

/// Video-only MP4 writer. Call finish explicitly; a dropped unfinished writer
/// may leave a truncated file. The caller chooses the output path.
pub struct Mp4Recorder {
    writer: IMFSinkWriter,
    stream: u32,
    settings: VideoSettings,
    frame_bytes: u32,
    next_index: u64,
    failed: bool,
    _runtime: MediaRuntime,
}
impl Mp4Recorder {
    /// Creates a new recording. Refuses existing paths (not an atomic
    /// cross-process reservation; use a private directory for untrusted paths).
    pub fn create(path: &Path, settings: VideoSettings) -> Result<Self> {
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
        let (writer, stream) = unsafe {
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 1)?;
            let attributes = attributes.ok_or_else(|| Error::from_hresult(E_POINTER))?;
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, u32::from(settings.allow_hardware))?;
            let writer = MFCreateSinkWriterFromURL(PCWSTR(wide.as_ptr()), None::<&IMFByteStream>, &attributes)?;
            let output = media_type(settings, &MFVideoFormat_H264, true)?;
            let stream = writer.AddStream(&output)?;
            let input = media_type(settings, &MFVideoFormat_NV12, false)?;
            writer.SetInputMediaType(stream, &input, None::<&IMFAttributes>)?;
            writer.BeginWriting()?;
            (writer, stream)
        };
        Ok(Self { writer, stream, settings, frame_bytes, next_index: 0, failed: false, _runtime: runtime })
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
        // SAFETY: MF runtime and writer are alive; buffer capacity is validated
        // below before copying. Sample retains its own reference to the buffer.
        let sample = unsafe {
            let buffer = MFCreateMemoryBuffer(self.frame_bytes)?;
            let mut ptr = std::ptr::null_mut();
            let mut capacity = 0u32;
            buffer.Lock(&mut ptr, Some(&mut capacity), None)?;
            let lock = BufferLock { buffer: &buffer, active: true };
            if ptr.is_null() || capacity < self.frame_bytes { return Err(Error::from_hresult(E_POINTER)); }
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            lock.unlock()?;
            buffer.SetCurrentLength(self.frame_bytes)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(start)?;
            sample.SetSampleDuration(end - start)?;
            sample
        };
        // SAFETY: writer is in writing state and sample matches its input media type.
        if let Err(error) = unsafe { self.writer.WriteSample(self.stream, &sample) } {
            self.failed = true;
            return Err(error);
        }
        self.next_index = next;
        Ok(())
    }

    pub fn frames_written(&self) -> u64 { self.next_index }

    /// Finalize the MP4 container. Errors propagate; no success on Drop.
    pub fn finish(self) -> Result<()> {
        // SAFETY: owned writer is live; consuming self prevents a second finalization.
        unsafe { self.writer.Finalize()? };
        if self.failed || self.next_index == 0 {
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
}
