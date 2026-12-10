// SPDX-License-Identifier: GPL-3.0-only
//! Enumerate registered hardware encoder candidates without activating them.
use windows::core::{GUID,Result,Error};
use windows::Win32::Foundation::E_POINTER;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use crate::recording::MediaRuntime;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Codec{H264,Hevc,Av1}
#[derive(Debug,Clone)]
pub struct EncoderCandidate{pub codec:Codec,pub name:Option<String>,pub clsid:Option<GUID>}
struct ActivationArray{ptr:*mut Option<IMFActivate>,count:u32}
impl Drop for ActivationArray{
    fn drop(&mut self){
        if !self.ptr.is_null(){
            // SAFETY: MFTEnumEx transferred ownership of count interface
            // pointers and the COM task-allocated array.
            unsafe{
                for i in 0..self.count as usize{std::ptr::drop_in_place(self.ptr.add(i));}
                CoTaskMemFree(Some(self.ptr.cast()));
            }
        }
    }
}
pub(crate) fn hardware_activations(codec:Codec)->Result<Vec<IMFActivate>>{
    let subtype=match codec{Codec::H264=>MFVideoFormat_H264,Codec::Hevc=>MFVideoFormat_HEVC,Codec::Av1=>MFVideoFormat_AV1};
    let input=MFT_REGISTER_TYPE_INFO{guidMajorType:MFMediaType_Video,guidSubtype:MFVideoFormat_NV12};
    let output=MFT_REGISTER_TYPE_INFO{guidMajorType:MFMediaType_Video,guidSubtype:subtype};
    let mut ptr=std::ptr::null_mut();
    let mut count=0;
    // SAFETY: initialized runtime, valid type descriptors and writable outputs.
    unsafe{MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER,MFT_ENUM_FLAG_HARDWARE|MFT_ENUM_FLAG_SORTANDFILTER,Some(&input),Some(&output),&mut ptr,&mut count)?};
    let array=ActivationArray{ptr,count};
    if count==0{return Ok(Vec::new())}
    if ptr.is_null(){return Err(Error::from_hresult(E_POINTER))}
    // SAFETY: guard owns initialized slots. Clone COM references before freeing the array.
    let slots=unsafe{std::slice::from_raw_parts(array.ptr,count as usize)};
    slots.iter().map(|slot|slot.clone().ok_or_else(||Error::from_hresult(E_POINTER))).collect()
}
pub fn hardware_encoders(codec:Codec)->Result<Vec<EncoderCandidate>>{
    let _runtime=MediaRuntime::new()?;
    let slots=hardware_activations(codec)?;
    let mut result=Vec::new();
    for activation in &slots{
        // SAFETY: activation is alive; bound string length before allocating.
        let (name,clsid)=unsafe{
            let name=activation.GetStringLength(&MFT_FRIENDLY_NAME_Attribute).ok().filter(|n|*n<=4096).and_then(|n|{
                let mut buf=vec![0u16;n as usize+1];
                let mut actual=0;
                activation.GetString(&MFT_FRIENDLY_NAME_Attribute,&mut buf,Some(&mut actual)).ok()?;
                Some(String::from_utf16_lossy(buf.get(..actual as usize)?))
            });
            (name,activation.GetGUID(&MFT_TRANSFORM_CLSID_Attribute).ok())
        };
        result.push(EncoderCandidate{codec,name,clsid});
    }
    Ok(result)
}
