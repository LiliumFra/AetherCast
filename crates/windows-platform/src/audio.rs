// SPDX-License-Identifier: GPL-3.0-only
//! Thread-confined WASAPI shared-mode capture, with explicit endpoint selection.
use std::{ffi::c_void, marker::PhantomData, rc::Rc};
use windows::core::{Error, Result, PCWSTR};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    CLSCTX_ALL, COINIT_MULTITHREADED,
};

pub(crate) struct Apartment(PhantomData<Rc<()>>);
impl Apartment {
    pub(crate) fn enter() -> Result<Self> {
        // SAFETY: reserved pointer is null; success (including S_FALSE) is balanced in Drop.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        Ok(Self(PhantomData))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: the guard is !Send and owns one successful initialization.
        unsafe { CoUninitialize() };
    }
}

struct TaskMem(*const c_void);
impl Drop for TaskMem {
    fn drop(&mut self) {
        // SAFETY: pointer is returned by a COM API that transfers task-allocator ownership.
        unsafe { CoTaskMemFree(Some(self.0)) };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureKind {
    Microphone,
    Loopback,
}
impl CaptureKind {
    fn flow(self) -> EDataFlow {
        match self { Self::Microphone => eCapture, Self::Loopback => eRender }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioEndpoint {
    pub id: String,
    pub kind: CaptureKind,
}

/// UI metadata is separate from the stable capture descriptor.
#[derive(Debug,Clone)]
pub struct NamedEndpoint{pub endpoint:AudioEndpoint,pub name:String}
pub fn named_endpoints()->Result<Vec<NamedEndpoint>>{
    let _apartment=Apartment::enter()?;
    let enumerator=enumerator()?;
    endpoints()?.into_iter().map(|endpoint|{
        let wide:Vec<u16>=endpoint.id.encode_utf16().chain(Some(0)).collect();
        // SAFETY: current endpoint ID is terminated and lives through the call.
        let name=unsafe{enumerator.GetDevice(PCWSTR(wide.as_ptr()))}.and_then(|device|friendly_name(&device))
            .unwrap_or_else(|_|format!("{:?} ({})",endpoint.kind,endpoint.id));
        Ok(NamedEndpoint{endpoint,name})
    }).collect()
}
fn friendly_name(device:&IMMDevice)->Result<String>{
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::System::Com::{STGM_READ,StructuredStorage::{PropVariantClear,PropVariantToStringAlloc}};
    // SAFETY: read-only store, valid property key. Clear the owned PROPVARIANT
    // even if the conversion fails; the returned string is task-allocated.
    unsafe{
        let store=device.OpenPropertyStore(STGM_READ)?;
        let mut value=store.GetValue(&PKEY_Device_FriendlyName)?;
        let result=PropVariantToStringAlloc(&value);
        let cleared=PropVariantClear(&mut value);
        let ptr=result?;
        let _allocation=TaskMem(ptr.0.cast());
        cleared?;
        if ptr.is_null(){return Err(Error::from_hresult(E_POINTER))}
        ptr.to_string().map_err(|_|Error::from_hresult(E_INVALIDARG))
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: caller holds an apartment guard; standard in-process COM class, no aggregation.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Active capture and render endpoints. IDs are opaque; no automatic fallback
/// to another microphone or output is performed.
pub fn endpoints() -> Result<Vec<AudioEndpoint>> {
    let _apartment = Apartment::enter()?;
    let enumerator = enumerator()?;
    let mut result = Vec::new();
    for kind in [CaptureKind::Microphone, CaptureKind::Loopback] {
        // SAFETY: live enumerator within its apartment.
        let collection = unsafe { enumerator.EnumAudioEndpoints(kind.flow(), DEVICE_STATE_ACTIVE)? };
        // SAFETY: live collection.
        let count = unsafe { collection.GetCount()? };
        for index in 0..count {
            // SAFETY: index is in bounds and the collection is live.
            let device = unsafe { collection.Item(index)? };
            // SAFETY: GetId transfers a NUL-terminated task-allocated string.
            let id = unsafe { device.GetId()? };
            let _allocation = TaskMem(id.0.cast());
            if id.is_null() { return Err(Error::from_hresult(E_POINTER)); }
            // SAFETY: owned string remains valid until _allocation drops.
            let id = unsafe { id.to_string() }.map_err(|_| Error::from_hresult(E_INVALIDARG))?;
            result.push(AudioEndpoint { id, kind });
        }
    }
    Ok(result)
}

/// Original WAVEFORMATEX bytes including any format-specific extension. The
/// caller must interpret the format before treating packets as PCM or float.
#[derive(Debug, Clone)]
pub struct AudioFormat {
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub block_align: u16,
    pub format_tag: u16,
    pub wave_format: Vec<u8>,
}

#[derive(Debug)]
pub struct AudioPacket {
    pub frames: u32,
    /// Native interleaved bytes; empty for a silent packet. Silence must be
    /// synthesized in the eventual mixer, rather than decoding this buffer.
    pub data: Vec<u8>,
    pub silent: bool,
    pub discontinuity: bool,
    /// QPC converted by WASAPI into 100 ns units; None on timestamp error.
    pub qpc_100ns: Option<u64>,
    pub device_position: u64,
}

struct PacketGuard<'a> {
    capture: &'a IAudioCaptureClient,
    frames: u32,
    active: bool,
}
impl PacketGuard<'_> {
    fn release(mut self) -> Result<()> {
        self.active = false;
        // SAFETY: this guard corresponds to a nonempty successful GetBuffer.
        unsafe { self.capture.ReleaseBuffer(self.frames) }
    }
}
impl Drop for PacketGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: this packet was acquired and has not been released.
            let _ = unsafe { self.capture.ReleaseBuffer(self.frames) };
        }
    }
}

/// Owns the native stream and apartment; fields drop in declaration order.
/// All operations run on the opening thread, with no background recording.
pub struct AudioCapture {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    format: AudioFormat,
    buffer_frames: u32,
    _apartment: Apartment,
}

impl AudioCapture {
    /// Open and start a shared-mode stream for an explicitly selected endpoint.
    /// Call on a dedicated MTA thread and drain packets frequently.
    pub fn open(endpoint: &AudioEndpoint) -> Result<Self> {
        if endpoint.id.is_empty() || endpoint.id.contains('\0') {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let apartment = Apartment::enter()?;
        let enumerator = enumerator()?;
        let id: Vec<u16> = endpoint.id.encode_utf16().chain(Some(0)).collect();
        // SAFETY: ID is terminated and lives through the call.
        let device = unsafe { enumerator.GetDevice(PCWSTR(id.as_ptr()))? };
        use windows::core::Interface;
        let native_endpoint: IMMEndpoint = device.cast()?;
        // SAFETY: live endpoint within the initialized apartment.
        if unsafe { native_endpoint.GetDataFlow()? } != endpoint.kind.flow() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        // SAFETY: live audio endpoint, no activation parameters.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
        // SAFETY: successful GetMixFormat returns a task-allocated format descriptor.
        let ptr = unsafe { client.GetMixFormat()? };
        let _allocation = TaskMem(ptr.cast());
        if ptr.is_null() { return Err(Error::from_hresult(E_POINTER)); }
        // SAFETY: descriptor contains at least WAVEFORMATEX; copy without alignment assumptions.
        let header = unsafe { ptr.read_unaligned() };
        let extra = usize::from(header.cbSize);
        let size = std::mem::size_of::<WAVEFORMATEX>() + extra;
        // SAFETY: WASAPI allocates WAVEFORMATEX plus cbSize bytes.
        let wave_format = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) }.to_vec();
        let format = AudioFormat {
            channels: header.nChannels, sample_rate: header.nSamplesPerSec,
            bits_per_sample: header.wBitsPerSample, block_align: header.nBlockAlign,
            format_tag: header.wFormatTag, wave_format,
        };
        if format.channels == 0 || format.sample_rate == 0 || format.block_align == 0 {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let flags = if endpoint.kind == CaptureKind::Loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        // SAFETY: format is the endpoint's own valid mix format, retained throughout Initialize.
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, ptr, None)? };
        // SAFETY: initialized live client; query capacity and capture interface.
        let buffer_frames = unsafe { client.GetBufferSize()? };
        // SAFETY: initialized capture/loopback stream provides this service.
        let capture: IAudioCaptureClient = unsafe { client.GetService()? };
        // SAFETY: initialized stream; GetService completed before Start.
        unsafe { client.Start()? };
        Ok(Self { capture, client, format, buffer_frames, _apartment: apartment })
    }

    pub fn format(&self) -> &AudioFormat { &self.format }

    /// Read one ready packet; returns None when there is no new data. Copies
    /// before releasing the native buffer, so callers never borrow COM memory.
    pub fn next_packet(&mut self) -> Result<Option<AudioPacket>> {
        // SAFETY: live capture client, no outstanding packet.
        if unsafe { self.capture.GetNextPacketSize()? } == 0 { return Ok(None); }
        let (mut data, mut frames, mut flags, mut position, mut qpc) =
            (std::ptr::null_mut(), 0u32, 0u32, 0u64, 0u64);
        // SAFETY: writable initialized output slots; self is exclusively borrowed.
        unsafe { self.capture.GetBuffer(&mut data, &mut frames, &mut flags, Some(&mut position), Some(&mut qpc))? };
        if frames == 0 { return Ok(None); }
        let guard = PacketGuard { capture: &self.capture, frames, active: true };
        let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        let bytes = (frames as usize).checked_mul(usize::from(self.format.block_align))
            .filter(|n| *n <= isize::MAX as usize && frames <= self.buffer_frames)
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        let data = if silent { Vec::new() } else {
            if data.is_null() { return Err(Error::from_hresult(E_POINTER)); }
            // SAFETY: WASAPI owns frames * block_align initialized bytes until ReleaseBuffer.
            unsafe { std::slice::from_raw_parts(data, bytes) }.to_vec()
        };
        guard.release()?;
        Ok(Some(AudioPacket {
            frames, data, silent,
            discontinuity: flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0,
            qpc_100ns: (flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0).then_some(qpc),
            device_position: position,
        }))
    }
}
impl Drop for AudioCapture {
    fn drop(&mut self) {
        // SAFETY: started client, still on its owning apartment thread.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Decode common native WASAPI layouts into little-endian PCM16 at the
/// original rate/channel count. No resampling or downmixing is performed.
#[derive(Clone, Copy, Debug)]
pub struct Pcm16Converter {
    channels: u16,
    bytes_per_sample: usize,
    float: bool,
}
impl Pcm16Converter {
    pub fn new(format: &AudioFormat) -> Result<Self> {
        let tag = if format.format_tag == 0xfffe {
            let extension = format.wave_format.get(18..40).ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
            let valid = u16::from_le_bytes([extension[0],extension[1]]);
            if valid == 0 || valid > format.bits_per_sample { return Err(Error::from_hresult(E_INVALIDARG)); }
            // KSDATAFORMAT_SUBTYPE_PCM / IEEE_FLOAT share the standard GUID tail.
            let guid = &extension[6..22];
            if guid[4..] != [0,0,16,0,128,0,0,170,0,56,155,113] || guid[1..4] != [0,0,0] {
                return Err(Error::from_hresult(E_INVALIDARG));
            }
            u16::from(guid[0])
        } else { format.format_tag };
        let float = tag == 3 && format.bits_per_sample == 32;
        if !float && !(tag == 1 && [8,16,24,32].contains(&format.bits_per_sample)) {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let bytes_per_sample = usize::from(format.bits_per_sample / 8);
        if ![1,2].contains(&format.channels) || usize::from(format.block_align) != usize::from(format.channels) * bytes_per_sample {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        Ok(Self { channels:format.channels,bytes_per_sample,float })
    }
    /// Preserve frame count, including native silence, and reject malformed
    /// packet lengths before reading. Non-finite floats are replaced by zero.
    pub fn convert(&self, packet: &AudioPacket, output: &mut Vec<u8>) -> Result<()> {
        let samples = usize::try_from(packet.frames).ok().and_then(|n| n.checked_mul(usize::from(self.channels)))
            .filter(|n| *n <= 2_000_000).ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        if !packet.silent && packet.data.len() != samples * self.bytes_per_sample {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        output.resize(samples * 2, 0);
        if packet.silent { output.fill(0); return Ok(()); }
        for (sample,dest) in packet.data.chunks_exact(self.bytes_per_sample).zip(output.chunks_exact_mut(2)) {
            let value = if self.float {
                let x = f32::from_le_bytes([sample[0],sample[1],sample[2],sample[3]]);
                if x.is_finite() { (x.clamp(-1.0,1.0)*32768.0).round().clamp(-32768.0,32767.0) as i16 } else { 0 }
            } else {
                match self.bytes_per_sample {
                    1 => (i16::from(sample[0])-128)*256,
                    2 => i16::from_le_bytes([sample[0],sample[1]]),
                    3 => i16::from_le_bytes([sample[1],sample[2]]),
                    4 => i16::from_le_bytes([sample[2],sample[3]]),
                    _ => unreachable!("validated sample width"),
                }
            };
            dest.copy_from_slice(&value.to_le_bytes());
        }
        Ok(())
    }
}

#[cfg(test)]
mod conversion_tests {
    use super::*;
    #[test]
    fn float_pcm16_saturates_and_preserves_silent_frames() {
        let mut converter = Pcm16Converter::new(&AudioFormat {
            channels: 1,sample_rate:48_000,bits_per_sample:32,block_align:4,format_tag:3,wave_format:Vec::new()
        }).unwrap();
        let mut packet = AudioPacket {
            frames:5,data:[-2.0f32,-0.5,0.0,2.0,f32::NAN].iter().flat_map(|x|x.to_le_bytes()).collect(),
            silent:false,discontinuity:false,qpc_100ns:Some(1),device_position:0,
        };
        let mut out=Vec::new();
        converter.convert(&packet,&mut out).unwrap();
        assert_eq!(out,[-32768i16,-16384,0,32767,0].iter().flat_map(|x|x.to_le_bytes()).collect::<Vec<_>>());
        packet.data.pop();
        assert!(converter.convert(&packet,&mut out).is_err());
        packet.silent=true;
        packet.data.clear();
        converter.convert(&packet,&mut out).unwrap();
        assert_eq!(out,vec![0;10]);
        converter.float=false;
        converter.bytes_per_sample=3;
        packet.silent=false;
        packet.frames=2;
        packet.data=vec![0,0,128,255,255,127];
        converter.convert(&packet,&mut out).unwrap();
        assert_eq!(out,vec![0,128,255,127]);
    }
}
