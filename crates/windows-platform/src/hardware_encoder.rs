// SPDX-License-Identifier: GPL-3.0-only
//! Explicit hardware H264 MFT, driven by asynchronous Media Foundation events.
//! CPU NV12 or same-device DXGI surface input; no software fallback.
use std::{mem::ManuallyDrop,time::{Duration,Instant}};
use windows::core::{Error,Interface,Result,GUID};
use windows::Win32::Foundation::{E_FAIL,E_INVALIDARG,E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11Device,ID3D11Texture2D,ID3D11Multithread};
use crate::gpu_video::Nv12Surface;
use crate::{codec_probe::hardware_activations,recording::{MediaRuntime,VideoSettings,media_type,create_sample,BufferLock}};

// The D3D11 compositor produces studio-range BT.709 NV12. Keep both
// negotiated media types aligned with those surfaces, without guessing the
// primaries or transfer of caller-supplied CPU buffers.
fn tag_composited_color(media: &IMFMediaType, composited: bool) -> Result<()> {
    if composited {
        // SAFETY: the media type is owned and these are Media Foundation enum attributes.
        unsafe {
            media.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            media.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        }
    }
    Ok(())
}

struct Activation(IMFActivate);
impl Drop for Activation{
    fn drop(&mut self){
        // SAFETY: this guard owns an activation whose object was requested.
        let _=unsafe{self.0.ShutdownObject()};
    }
}
pub struct HardwarePacket{pub time_100ns:i64,pub annex_b:Vec<u8>}
pub struct HardwareEncoder{
    events:IMFMediaEventGenerator,transform:IMFTransform,_activation:Activation,
    settings:VideoSettings,index:u64,credits:u32,failed:bool,
    _manager:Option<IMFDXGIDeviceManager>,
    device:Option<ID3D11Device>,
    pub clsid:GUID,
    _runtime:MediaRuntime,
}
impl HardwareEncoder{
    /// Select an exact registered H264 CLSID. Reject unsupported configuration,
    /// async model or nonzero stream IDs; never silently choose another encoder.
    pub fn open(clsid:GUID,settings:VideoSettings)->Result<Self>{
        Self::open_inner(clsid,settings,None)
    }
    /// Require D3D11-aware input on the same native device as the surface.
    /// The caller must supply a fresh surface per frame; no CPU readback.
    pub fn open_for_surface(clsid:GUID,settings:VideoSettings,surface:&Nv12Surface)->Result<Self>{
        if surface.dimensions()!=(settings.width,settings.height){return Err(Error::from_hresult(E_INVALIDARG))}
        // SAFETY: live texture returns an owned device reference.
        let device=unsafe{surface.texture.GetDevice()?};
        Self::open_inner(clsid,settings,Some(device))
    }
    fn open_inner(clsid:GUID,settings:VideoSettings,device:Option<ID3D11Device>)->Result<Self>{
        settings.frame_bytes()?;
        let runtime=MediaRuntime::new()?;
        let mut matches=hardware_activations(crate::codec_probe::Codec::H264)?.into_iter().filter(|a|{
            // SAFETY: owned activation and valid attribute key.
            unsafe{a.GetGUID(&MFT_TRANSFORM_CLSID_Attribute)}.ok()==Some(clsid)
        });
        let selected=matches.next().ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
        if matches.next().is_some(){return Err(Error::from_hresult(E_INVALIDARG))}
        let activation=Activation(selected);
        // SAFETY: MF/COM initialized; all objects are owned, stream types checked.
        let (transform,events,manager)=unsafe{
            let t:IMFTransform=activation.0.ActivateObject()?;
            let attrs=t.GetAttributes()?;
            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC)?==0{return Err(Error::from_hresult(E_FAIL))}
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK,1)?;
            let manager=if let Some(device)=device.as_ref(){
                if attrs.GetUINT32(&MF_SA_D3D11_AWARE)?==0{return Err(Error::from_hresult(E_FAIL))}
                let mt:ID3D11Multithread=device.GetImmediateContext()?.cast()?;
                mt.SetMultithreadProtected(true);
                let mut token=0;
                let mut manager=None;
                MFCreateDXGIDeviceManager(&mut token,&mut manager)?;
                let manager=manager.ok_or_else(||Error::from_hresult(E_POINTER))?;
                manager.ResetDevice(device,token)?;
                t.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,manager.as_raw() as usize)?;
                Some(manager)
            }else{None};
            let (mut inputs,mut outputs)=(0,0);
            t.GetStreamCount(&mut inputs,&mut outputs)?;
            if inputs!=1||outputs!=1{return Err(Error::from_hresult(E_INVALIDARG))}
            let (mut input,mut output)=([0u32],[0u32]);
            match t.GetStreamIDs(&mut input,&mut output){
                Ok(()) if input==[0]&&output==[0]=>{},
                Err(e) if e.code()==windows::Win32::Foundation::E_NOTIMPL=>{},
                _=>return Err(Error::from_hresult(E_INVALIDARG)),
            }
            let media=media_type(settings,&MFVideoFormat_H264,true)?;
            media.SetUINT32(&MF_MT_MPEG2_PROFILE,eAVEncH264VProfile_Base.0 as u32)?;
            let input_media=media_type(settings,&MFVideoFormat_NV12,false)?;
            tag_composited_color(&media,device.is_some())?;
            tag_composited_color(&input_media,device.is_some())?;
            t.SetOutputType(0,&media,0)?;
            t.SetInputType(0,&input_media,0)?;
            let events:IMFMediaEventGenerator=t.cast()?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM,0)?;
            (t,events,manager)
        };
        Ok(Self{events,transform,_activation:activation,settings,index:0,credits:0,failed:false,_manager:manager,device,clsid,_runtime:runtime})
    }
    /// Optional Annex B sequence header from the negotiated media type.
    pub fn sequence_header(&self)->Result<Option<Vec<u8>>>{
        // SAFETY: owned configured transform and bounded initialized storage.
        unsafe{
            let media=self.transform.GetOutputCurrentType(0)?;
            let size=match media.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER){
                Ok(size)=>size,
                Err(e) if e.code()==MF_E_ATTRIBUTENOTFOUND=>return Ok(None),
                Err(e)=>return Err(e),
            };
            if size==0{return Ok(None)}
            if size>65536{return Err(Error::from_hresult(E_INVALIDARG))}
            let mut header=vec![0;size as usize];
            let mut actual=0;
            media.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER,&mut header,Some(&mut actual))?;
            if actual==0||actual>size{return Err(Error::from_hresult(E_FAIL))}
            header.truncate(actual as usize);
            Ok(Some(header))
        }
    }
    fn event(&self,deadline:Instant)->Result<u32>{
        loop{
            if Instant::now()>=deadline{return Err(Error::from_hresult(E_FAIL))}
            // SAFETY: live asynchronous event generator, explicitly nonblocking.
            match unsafe{self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT)}{
                Ok(event)=>{
                    // SAFETY: owned event and no external pointers.
                    unsafe{event.GetStatus()?.ok()?;return event.GetType();}
                }
                Err(e) if e.code()==MF_E_NO_EVENTS_AVAILABLE=>std::thread::sleep(Duration::from_millis(2)),
                Err(e)=>return Err(e),
            }
        }
    }
    fn one_output(&self)->Result<HardwarePacket>{
        // SAFETY: called only in response to METransformHaveOutput. Own all
        // samples/events on success and failure; bound caller allocations.
        unsafe{
            let info=self.transform.GetOutputStreamInfo(0)?;
            let sample=if info.dwFlags&MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32!=0{None}else{
                if info.cbSize>32*1024*1024{return Err(Error::from_hresult(E_FAIL))}
                let sample=MFCreateSample()?;
                sample.AddBuffer(&MFCreateAlignedMemoryBuffer(info.cbSize.max(4096),info.cbAlignment.saturating_sub(1))?)?;
                Some(sample)
            };
            let mut data=[MFT_OUTPUT_DATA_BUFFER{dwStreamID:0,pSample:ManuallyDrop::new(sample),dwStatus:0,pEvents:ManuallyDrop::new(None)}];
            let mut status=0;
            let result=self.transform.ProcessOutput(0,&mut data,&mut status);
            let sample=ManuallyDrop::take(&mut data[0].pSample);
            drop(ManuallyDrop::take(&mut data[0].pEvents));result?;
            if data[0].dwStatus&MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32==MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32{return Err(Error::from_hresult(E_FAIL))}
            let sample=sample.ok_or_else(||Error::from_hresult(E_POINTER))?;
            let time=sample.GetSampleTime()?;
            let buffer=sample.ConvertToContiguousBuffer()?;
            let (mut ptr,mut capacity,mut length)=(std::ptr::null_mut(),0,0);
            buffer.Lock(&mut ptr,Some(&mut capacity),Some(&mut length))?;
            let lock=BufferLock{buffer:&buffer,active:true};
            if ptr.is_null()||length==0||length>capacity||length>32*1024*1024{return Err(Error::from_hresult(E_FAIL))}
            let annex_b=std::slice::from_raw_parts(ptr,length as usize).to_vec();
            lock.unlock()?;
            Ok(HardwarePacket{time_100ns:time,annex_b})
        }
    }
    /// Wait for input credit; collect preceding output events, then submit one
    /// frame. The event wait is bounded; driver calls themselves may block.
    pub fn encode(&mut self,nv12:&[u8])->Result<Vec<HardwarePacket>>{
        if self.failed||self.device.is_some()||nv12.len()!=self.settings.frame_bytes()? as usize{return Err(Error::from_hresult(E_INVALIDARG))}
        let start=self.settings.boundary(self.index)?;
        let next=self.index.checked_add(1).ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
        let sample=create_sample(nv12,start,self.settings.boundary(next)?-start)?;
        self.submit(sample)
    }
    pub fn encode_surface(&mut self,surface:&Nv12Surface)->Result<Vec<HardwarePacket>>{
        if self.failed||surface.dimensions()!=(self.settings.width,self.settings.height){return Err(Error::from_hresult(E_INVALIDARG))}
        let device=self.device.as_ref().ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
        // SAFETY: owned source and device manager, no CPU mapping. Media
        // buffer retains the texture until the transform releases the sample.
        let sample=unsafe{
            if surface.texture.GetDevice()?!=device.clone(){return Err(Error::from_hresult(E_INVALIDARG))}
            let buffer=MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID,&surface.texture,0,false)?;
            let two_d:IMF2DBuffer=buffer.cast()?;
            let length=two_d.GetContiguousLength()?;
            if length!=self.settings.frame_bytes()?{return Err(Error::from_hresult(E_INVALIDARG))}
            buffer.SetCurrentLength(length)?;
            let sample=MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            let start=self.settings.boundary(self.index)?;
            let next=self.index.checked_add(1).ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
            sample.SetSampleTime(start)?;
            sample.SetSampleDuration(self.settings.boundary(next)?-start)?;
            sample
        };
        self.submit(sample)
    }
    fn submit(&mut self,sample:IMFSample)->Result<Vec<HardwarePacket>>{
        let result=self.encode_inner(sample);
        if result.is_err(){self.failed=true}
        result
    }
    fn encode_inner(&mut self,sample:IMFSample)->Result<Vec<HardwarePacket>>{
        let deadline=Instant::now()+Duration::from_secs(3);
        let mut out=Vec::new();
        while self.credits==0{
            let event=self.event(deadline)?;
            if event==METransformNeedInput.0 as u32{self.credits=1}
            else if event==METransformHaveOutput.0 as u32{
                out.push(self.one_output()?);
                if out.len()>256{return Err(Error::from_hresult(E_FAIL))}
            }
        }
        let next=self.index.checked_add(1).ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
        // SAFETY: one NeedInput credit has been received for this stream.
        unsafe{self.transform.ProcessInput(0,&sample,0)?;}
        self.credits-=1;self.index=next;
        Ok(out)
    }
    pub fn finish(self)->Result<Vec<HardwarePacket>>{
        if self.failed{return Err(Error::from_hresult(E_FAIL))}
        // SAFETY: configured async transform; no concurrent input.
        unsafe{
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM,0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN,0)?;
        }
        let deadline=Instant::now()+Duration::from_secs(5);
        let mut out=Vec::new();
        loop{
            let event=self.event(deadline)?;
            if event==METransformDrainComplete.0 as u32{return Ok(out)}
            if event==METransformHaveOutput.0 as u32{
                out.push(self.one_output()?);
                if out.len()>256{return Err(Error::from_hresult(E_FAIL))}
            }
        }
    }
}
impl Drop for HardwareEncoder{
    fn drop(&mut self){
        // SAFETY: all resources still live; the activation guard shuts down after interfaces drop.
        unsafe{
            let _=self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH,0);
            let _=self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING,0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_composited_video_but_does_not_guess_cpu_primaries() -> Result<()> {
        let _runtime = MediaRuntime::new()?;
        // SAFETY: Media Foundation and COM are initialized for this thread.
        unsafe {
            let gpu = MFCreateMediaType()?;
            let cpu = MFCreateMediaType()?;
            tag_composited_color(&gpu, true)?;
            tag_composited_color(&cpu, false)?;
            assert_eq!(gpu.GetUINT32(&MF_MT_VIDEO_PRIMARIES)?, MFVideoPrimaries_BT709.0 as u32);
            assert_eq!(gpu.GetUINT32(&MF_MT_TRANSFER_FUNCTION)?, MFVideoTransFunc_709.0 as u32);
            assert_eq!(cpu.GetUINT32(&MF_MT_VIDEO_PRIMARIES).unwrap_err().code(), MF_E_ATTRIBUTENOTFOUND);
            assert_eq!(cpu.GetUINT32(&MF_MT_TRANSFER_FUNCTION).unwrap_err().code(), MF_E_ATTRIBUTENOTFOUND);
        }
        Ok(())
    }
}
