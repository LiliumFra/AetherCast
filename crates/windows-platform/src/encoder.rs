// SPDX-License-Identifier: GPL-3.0-only
//! Synchronous Microsoft software H.264 encoder. Separate from the MP4 sink.
use std::mem::ManuallyDrop;
use windows::core::{Error, Result};
use windows::Win32::Foundation::{E_FAIL,E_INVALIDARG,E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance,CLSCTX_INPROC_SERVER};
use crate::{avc::{AccessUnit,AvcPacketizer},recording::{MediaRuntime,VideoSettings,media_type,create_sample,BufferLock}};

pub struct EncodedFrame {
    pub time_100ns: i64,
    pub access_unit: AccessUnit,
}

pub struct H264Encoder {
    transform: IMFTransform,
    settings: VideoSettings,
    frame_bytes: usize,
    next_index: u64,
    packetizer: AvcPacketizer,
    failed: bool,
    _runtime: MediaRuntime,
}
impl H264Encoder {
    /// Baseline profile, software transform, one input/output stream. This
    /// deliberately does not select asynchronous hardware encoders.
    pub fn new(mut settings: VideoSettings)->Result<Self>{
        settings.allow_hardware=false;
        let frame_bytes=settings.frame_bytes()? as usize;
        let runtime=MediaRuntime::new()?;
        let mut packetizer=AvcPacketizer::default();
        // SAFETY: COM and MF initialized on this thread; all interfaces owned.
        let transform:IMFTransform=unsafe{
            let t:IMFTransform=CoCreateInstance(&CMSH264EncoderMFT,None,CLSCTX_INPROC_SERVER)?;
            let output=media_type(settings,&MFVideoFormat_H264,true)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE,eAVEncH264VProfile_Base.0 as u32)?;
            t.SetOutputType(0,&output,0)?;
            t.SetInputType(0,&media_type(settings,&MFVideoFormat_NV12,false)?,0)?;
            let current=t.GetOutputCurrentType(0)?;
            if let Ok(size)=current.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER){
                if size>0 && size<=65536 {
                    let mut header=vec![0;size as usize];
                    let mut actual=0;
                    current.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER,&mut header,Some(&mut actual))?;
                    if actual>size{return Err(Error::from_hresult(E_FAIL))}
                    packetizer.ingest_header(&header[..actual as usize]).map_err(|_|Error::from_hresult(E_FAIL))?;
                }
            }
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM,0)?;
            t
        };
        Ok(Self{transform,settings,frame_bytes,next_index:0,packetizer,failed:false,_runtime:runtime})
    }

    /// Returns zero or more complete access units. A terminal error poisons
    /// the session; recreate it rather than replaying ambiguous input.
    pub fn encode(&mut self, nv12:&[u8])->Result<Vec<EncodedFrame>>{
        if self.failed||nv12.len()!=self.frame_bytes{return Err(Error::from_hresult(E_INVALIDARG))}
        let result=self.encode_inner(nv12);
        if result.is_err(){self.failed=true}
        result
    }
    fn encode_inner(&mut self,nv12:&[u8])->Result<Vec<EncodedFrame>>{
        let next=self.next_index.checked_add(1).ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
        let start=self.settings.boundary(self.next_index)?;
        let end=self.settings.boundary(next)?;
        let sample=create_sample(nv12,start,end-start)?;
        let mut output=self.drain_available()?;
        // SAFETY: synchronous transform is configured and previous output drained.
        unsafe{self.transform.ProcessInput(0,&sample,0)?};
        self.next_index=next;
        output.extend(self.drain_available()?);
        Ok(output)
    }
    fn drain_available(&mut self)->Result<Vec<EncodedFrame>>{
        let mut frames=Vec::new();
        for (time,bytes) in drain_transform(&self.transform)? {
            if time<0{return Err(Error::from_hresult(E_FAIL))}
            if let Some(access_unit)=self.packetizer.packetize(&bytes).map_err(|_|Error::from_hresult(E_FAIL))?{
                frames.push(EncodedFrame{time_100ns:time,access_unit});
            }
        }
        Ok(frames)
    }
    /// End stream and drain delayed access units. Consume the session.
    pub fn finish(mut self)->Result<Vec<EncodedFrame>>{
        if self.failed{return Err(Error::from_hresult(E_FAIL))}
        // SAFETY: initialized synchronous transform, no concurrent operations.
        unsafe{
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM,0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN,0)?;
        }
        self.drain_available()
    }
}
impl Drop for H264Encoder{
    fn drop(&mut self){
        // SAFETY: transform remains alive within its runtime; discard pending input.
        unsafe{
            let _=self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH,0);
            let _=self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING,0);
        }
    }
}

pub(crate) fn drain_transform(transform:&IMFTransform)->Result<Vec<(i64,Vec<u8>)>>{
        let mut frames=Vec::new();
        for _ in 0..256{
            // SAFETY: configured synchronous transform, stream zero.
            let info=unsafe{transform.GetOutputStreamInfo(0)?};
            let provides=info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 !=0;
            let sample=if provides{None}else{
                if info.cbSize>32*1024*1024{return Err(Error::from_hresult(E_FAIL))}
                // SAFETY: initialized runtime and valid capacity/alignment mask.
                Some(unsafe{
                    let sample=MFCreateSample()?;
                    let buffer=MFCreateAlignedMemoryBuffer(info.cbSize.max(4096),info.cbAlignment.saturating_sub(1))?;
                    sample.AddBuffer(&buffer)?;
                    sample
                })
            };
            let mut data=[MFT_OUTPUT_DATA_BUFFER{dwStreamID:0,pSample:ManuallyDrop::new(sample),dwStatus:0,pEvents:ManuallyDrop::new(None)}];
            let mut status=0;
            // SAFETY: output array and status valid. Take ownership of both
            // manually-dropped COM references even when ProcessOutput fails.
            let result=unsafe{transform.ProcessOutput(0,&mut data,&mut status)};
            // SAFETY: each field is initialized and extracted exactly once.
            let (sample,events)=unsafe{(ManuallyDrop::take(&mut data[0].pSample),ManuallyDrop::take(&mut data[0].pEvents))};
            drop(events);
            match result{
                Err(e) if e.code()==MF_E_TRANSFORM_NEED_MORE_INPUT=>return Ok(frames),
                Err(e)=>return Err(e),
                Ok(())=>{}
            }
            let Some(sample)=sample else {continue};
            if data[0].dwStatus & MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32 == MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32 {continue}
            // SAFETY: owned sample, buffer and initialized output pointers.
            let (time,bytes)=unsafe{
                let time=sample.GetSampleTime()?;
                let buffer=sample.ConvertToContiguousBuffer()?;
                let mut ptr=std::ptr::null_mut();
                let mut capacity=0;
                let mut length=0;
                buffer.Lock(&mut ptr,Some(&mut capacity),Some(&mut length))?;
                let lock=BufferLock{buffer:&buffer,active:true};
                if ptr.is_null()||length==0||length>capacity||length>32*1024*1024{return Err(Error::from_hresult(E_POINTER))}
                let bytes=std::slice::from_raw_parts(ptr,length as usize).to_vec();
                lock.unlock()?;
                (time,bytes)
            };
            frames.push((time,bytes));
        }
        Err(Error::from_hresult(E_FAIL))
    }

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn software_encoder_emits_config_and_access_units(){
        let settings=VideoSettings{width:320,height:240,fps:30,bitrate:500_000,allow_hardware:false};
        let mut encoder=H264Encoder::new(settings).unwrap();
        let mut frame=vec![128;settings.frame_bytes().unwrap() as usize];
        let mut packets=Vec::new();
        for i in 0..30u8{
            frame[..320*240].fill(32+i*4);
            packets.extend(encoder.encode(&frame).unwrap());
        }
        packets.extend(encoder.finish().unwrap());
        assert_eq!(packets.len(),30);
        assert!(packets[0].access_unit.keyframe);
        assert!(packets[0].access_unit.configuration.is_some());
        assert!(packets.windows(2).all(|w|w[0].time_100ns<w[1].time_100ns));
    }
}
