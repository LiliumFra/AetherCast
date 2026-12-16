// SPDX-License-Identifier: GPL-3.0-only
//! Native camera and file video sources, synchronous decoded NV12 frames.
use std::{os::windows::ffi::OsStrExt,path::Path};
use windows::core::{Error,Interface,PCWSTR,Result,GUID};
use windows::Win32::Foundation::{E_FAIL,E_INVALIDARG,E_POINTER};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use crate::recording::{MediaRuntime,BufferLock};
#[path = "source_reader_state.rs"]
mod source_reader_state;
use source_reader_state::ReaderState;

#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CameraInfo{pub name:String,pub symbolic_link:String}
struct Activations{ptr:*mut Option<IMFActivate>,count:u32}
impl Drop for Activations{
    fn drop(&mut self){
        if !self.ptr.is_null(){
            // SAFETY: MF transferred count initialized COM slots and task memory.
            unsafe{
                for i in 0..self.count as usize{std::ptr::drop_in_place(self.ptr.add(i));}
                CoTaskMemFree(Some(self.ptr.cast()));
            }
        }
    }
}
fn attributes(capacity:u32)->Result<IMFAttributes>{
    let mut attrs=None;
    // SAFETY: initialized MF runtime; writable option.
    unsafe{MFCreateAttributes(&mut attrs,capacity)?}
    attrs.ok_or_else(||Error::from_hresult(E_POINTER))
}
fn reader_attributes()->Result<IMFAttributes>{
    let attrs=attributes(1)?;
    // SAFETY: owned attributes. Allow MF's video processor to negotiate
    // supported native camera/decoder formats into NV12.
    unsafe{attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING,1)?;}
    Ok(attrs)
}
fn camera_attributes()->Result<IMFAttributes>{
    let attrs=attributes(2)?;
    // SAFETY: owned attributes and valid keys.
    unsafe{attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;}
    Ok(attrs)
}
fn string(attrs:&IMFAttributes,key:&GUID)->Result<String>{
    // SAFETY: live interface, bounded buffer and valid key.
    unsafe{
        let len=attrs.GetStringLength(key)?;
        if len>32768{return Err(Error::from_hresult(E_INVALIDARG))}
        let mut buf=vec![0u16;len as usize+1];
        let mut actual=0;
        attrs.GetString(key,&mut buf,Some(&mut actual))?;
        let slice=buf.get(..actual as usize).ok_or_else(||Error::from_hresult(E_FAIL))?;
        String::from_utf16(slice).map_err(|_|Error::from_hresult(E_INVALIDARG))
    }
}
/// Metadata only; does not activate cameras.
pub fn cameras()->Result<Vec<CameraInfo>>{
    let _runtime=MediaRuntime::new()?;
    let attrs=camera_attributes()?;
    let (mut ptr,mut count)=(std::ptr::null_mut(),0);
    // SAFETY: valid attributes and writable outputs.
    unsafe{MFEnumDeviceSources(&attrs,&mut ptr,&mut count)?;}
    let array=Activations{ptr,count};
    if count==0{return Ok(Vec::new())}
    if ptr.is_null(){return Err(Error::from_hresult(E_POINTER))}
    // SAFETY: array guard keeps all initialized slots alive.
    let slots=unsafe{std::slice::from_raw_parts(array.ptr,count as usize)};
    slots.iter().map(|s|{
        let a=s.as_ref().ok_or_else(||Error::from_hresult(E_POINTER))?;
        Ok(CameraInfo{name:string(a,&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)?,symbolic_link:string(a,&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)?})
    }).collect()
}
struct Source(IMFMediaSource);
impl Drop for Source{
    fn drop(&mut self){
        // SAFETY: this guard owns an explicitly opened device; shutdown after reader drops.
        let _=unsafe{self.0.Shutdown()};
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct VideoFormat{pub width:u32,pub height:u32,pub fps_numerator:u32,pub fps_denominator:u32,stride:u32,pub yuv_matrix:Option<u32>,pub nominal_range:Option<u32>}
impl VideoFormat{
    fn bytes(self)->usize{self.width as usize*self.height as usize*3/2}
}
pub struct VideoFrame{pub time_100ns:i64,pub format:VideoFormat,pub nv12:Vec<u8>}
pub enum ReadFrame{Frame(VideoFrame),Gap,End}
pub struct VideoSource{
    reader:IMFSourceReader,
    // Device source shutdown follows reader release.
    _source:Option<Source>,
    format:VideoFormat,
    state:ReaderState,
    _runtime:MediaRuntime,
}
const VIDEO:u32=MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
impl VideoSource{
    /// Open only an explicitly selected current camera symbolic link.
    pub fn open_camera(selected:&CameraInfo)->Result<Self>{
        let runtime=MediaRuntime::new()?;
        if !cameras()?.iter().any(|c|c.symbolic_link==selected.symbolic_link){
            return Err(Error::from_hresult(E_INVALIDARG))
        }
        let attrs=camera_attributes()?;
        let wide:Vec<_>=selected.symbolic_link.encode_utf16().chain(Some(0)).collect();
        // SAFETY: validated current symbolic link, live NUL-terminated buffer.
        let source=Source(unsafe{
            attrs.SetString(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,PCWSTR(wide.as_ptr()))?;
            MFCreateDeviceSource(&attrs)?
        });
        // SAFETY: live owned media source, synchronous reader.
        let reader=unsafe{MFCreateSourceReaderFromMediaSource(&source.0,&reader_attributes()?)?};
        Self::configure(reader,Some(source),runtime)
    }
    /// Explicit filesystem file, no URL source resolver or implicit network URL.
    /// A mounted or redirected filesystem may itself be remote.
    pub fn open_file(path:&Path)->Result<Self>{
        let path=path.canonicalize().map_err(|_|Error::from_hresult(E_INVALIDARG))?;
        if !path.is_file(){return Err(Error::from_hresult(E_INVALIDARG))}
        let wide:Vec<_>=path.as_os_str().encode_wide().chain(Some(0)).collect();
        let runtime=MediaRuntime::new()?;
        // SAFETY: terminated local filesystem path, read-only existing file.
        let reader=unsafe{
            let stream=MFCreateFile(MF_ACCESSMODE_READ,MF_OPENMODE_FAIL_IF_NOT_EXIST,MF_FILEFLAGS_NONE,PCWSTR(wide.as_ptr()))?;
            MFCreateSourceReaderFromByteStream(&stream,&reader_attributes()?)?
        };
        Self::configure(reader,None,runtime)
    }
    fn configure(reader:IMFSourceReader,source:Option<Source>,runtime:MediaRuntime)->Result<Self>{
        // Put resources in final drop order before any fallible configuration.
        let mut this=Self{reader,_source:source,format:VideoFormat{width:0,height:0,fps_numerator:0,fps_denominator:0,stride:0,yuv_matrix:None,nominal_range:None},state:ReaderState::Ready,_runtime:runtime};
        // SAFETY: owned synchronous reader; explicitly disable all other tracks.
        unsafe{
            this.reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32,false)?;
            this.reader.SetStreamSelection(VIDEO,true)?;
            let media=MFCreateMediaType()?;
            media.SetGUID(&MF_MT_MAJOR_TYPE,&MFMediaType_Video)?;
            media.SetGUID(&MF_MT_SUBTYPE,&MFVideoFormat_NV12)?;
            this.reader.SetCurrentMediaType(VIDEO,None,&media)?;
        }
        this.format=this.read_format()?;
        Ok(this)
    }
    fn read_format(&self)->Result<VideoFormat>{
        // SAFETY: live configured reader and known attribute types.
        unsafe{
            let media=self.reader.GetCurrentMediaType(VIDEO)?;
            if media.GetGUID(&MF_MT_SUBTYPE)?!=MFVideoFormat_NV12{return Err(Error::from_hresult(E_INVALIDARG))}
            let size=media.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let width=(size>>32) as u32;let height=size as u32;
            let rate=media.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(0);
            let stride=media.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(width);
            if !(2..=7680).contains(&width)||!(2..=4320).contains(&height)||width%2!=0||height%2!=0||stride<width||stride>32768{
                return Err(Error::from_hresult(E_INVALIDARG))
            }
            Ok(VideoFormat{width,height,fps_numerator:(rate>>32) as u32,fps_denominator:rate as u32,stride,yuv_matrix:media.GetUINT32(&MF_MT_YUV_MATRIX).ok(),nominal_range:media.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok()})
        }
    }
    pub fn format(&self)->VideoFormat{self.format}
    /// Synchronous read may block on a camera driver. Run on a dedicated worker.
    /// The returned frame owns its bytes and original source timestamp.
    pub fn read(&mut self)->Result<ReadFrame>{
        match self.state {
            ReaderState::Failed => return Err(Error::from_hresult(E_FAIL)),
            ReaderState::Ended => return Ok(ReadFrame::End),
            ReaderState::Ready => {}
        }
        let (mut flags,mut time,mut sample)=(0,0,None);
        // SAFETY: owned reader, writable outputs, no concurrent read.
        let result=unsafe{self.reader.ReadSample(VIDEO,0,None,Some(&mut flags),Some(&mut time),Some(&mut sample))};
        // An error flag takes precedence over EOF or a media type change.
        // Microsoft requires that this reader not be used again after it.
        let usable=self.state.observe(
            flags&MF_SOURCE_READERF_ERROR.0 as u32!=0,
            flags&MF_SOURCE_READERF_ENDOFSTREAM.0 as u32!=0,
        );
        result?;
        if !usable{return Err(Error::from_hresult(E_FAIL))}
        if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            let format = self.read_format();
            self.format = self.state.refresh_format(format)?;
        }
        let Some(sample)=sample else{return Ok(if self.state==ReaderState::Ended{ReadFrame::End}else{ReadFrame::Gap})};
        let mut nv12=vec![0;self.format.bytes()];
        // SAFETY: sample owns its media buffers. Only initialized contiguous
        // bytes are copied, and every successful Lock is balanced.
        unsafe{
            let buffer=sample.ConvertToContiguousBuffer()?;
            if let Ok(two_d)=buffer.cast::<IMF2DBuffer>(){
                if two_d.GetContiguousLength()? as usize!=nv12.len(){return Err(Error::from_hresult(E_INVALIDARG))}
                two_d.ContiguousCopyTo(&mut nv12)?;
            }else{
                // Linear buffer: accept only an exact tightly packed layout.
                if self.format.stride!=self.format.width{return Err(Error::from_hresult(E_INVALIDARG))}
                let (mut ptr,mut capacity,mut length)=(std::ptr::null_mut(),0,0);
                buffer.Lock(&mut ptr,Some(&mut capacity),Some(&mut length))?;
                let lock=BufferLock{buffer:&buffer,active:true};
                if ptr.is_null()||length>capacity||length as usize!=nv12.len(){return Err(Error::from_hresult(E_INVALIDARG))}
                nv12.copy_from_slice(std::slice::from_raw_parts(ptr,length as usize));
                lock.unlock()?;
            }
        }
        Ok(ReadFrame::Frame(VideoFrame{time_100ns:time,format:self.format,nv12}))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::recording::{Mp4Recorder,VideoSettings};
    #[test]
    fn recorded_file_decodes_through_production_source(){
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("aethercast-source-{}-{stamp}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(dir.clone());
        let path=dir.join("source.mp4");
        let settings=VideoSettings{width:320,height:240,fps:30,bitrate:500_000,allow_hardware:false};
        let mut recorder=Mp4Recorder::create(&path,settings).unwrap();
        let mut pixels=vec![128;settings.frame_bytes().unwrap() as usize];
        for i in 0..30u8{
            pixels[..320*240].fill(32+i*4);
            recorder.write_nv12(&pixels).unwrap();
        }
        recorder.finish().unwrap();
        let mut source=VideoSource::open_file(&path).unwrap();
        assert_eq!((source.format().width,source.format().height),(320,240));
        let mut count=0;
        let mut last=None;
        let mut ended=false;
        for _ in 0..128{
            match source.read().unwrap(){
                ReadFrame::Frame(frame)=>{
                    assert_eq!(frame.nv12.len(),320*240*3/2);
                    assert!(last.is_none_or(|t|frame.time_100ns>=t));
                    last=Some(frame.time_100ns);count+=1;
                }
                ReadFrame::Gap=>{},
                ReadFrame::End=>{ended=true;break}
            }
        }
        assert!(ended);
        assert_eq!(count,30);
        assert!(matches!(source.read().unwrap(),ReadFrame::End));
    }
}
