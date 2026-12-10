// SPDX-License-Identifier: GPL-3.0-only
//! Synchronous native AAC-LC elementary encoder (no ADTS or MP4 wrapper).
use windows::core::{Error,Result};
use windows::Win32::Foundation::{E_FAIL,E_INVALIDARG};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance,CLSCTX_INPROC_SERVER};
use crate::{encoder::drain_transform,recording::{AudioSettings,MediaRuntime,audio_type,create_sample}};

const FRAMES:usize=1024;
const MAX_INPUT:usize=48_000*4;

pub struct AacFrame {
    pub time_100ns:i64,
    pub data:Vec<u8>,
}

pub struct AacEncoder {
    transform:IMFTransform,
    settings:AudioSettings,
    config:[u8;2],
    pending:Vec<u8>,
    submitted:u64,
    failed:bool,
    _runtime:MediaRuntime,
}
impl AacEncoder {
    /// This publishing path uses stereo at 44.1 or 48 kHz, matching the
    /// inherited FLV contract. Mono/multichannel sources require conversion.
    pub fn new(settings:AudioSettings)->Result<Self>{
        if settings.channels!=2 || ![44_100,48_000].contains(&settings.sample_rate){
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let config=if settings.sample_rate==48_000{[0x11,0x90]}else{[0x12,0x10]};
        let runtime=MediaRuntime::new()?;
        // SAFETY: live COM apartment and MF runtime; one synchronous stream.
        let transform:IMFTransform=unsafe{
            let t:IMFTransform=CoCreateInstance(&AACMFTEncoder,None,CLSCTX_INPROC_SERVER)?;
            t.SetInputType(0,&audio_type(settings,false)?,0)?;
            t.SetOutputType(0,&audio_type(settings,true)?,0)?;
            let output=t.GetOutputCurrentType(0)?;
            let size=output.GetBlobSize(&MF_MT_USER_DATA)?;
            if !(14..=4096).contains(&size){return Err(Error::from_hresult(E_FAIL))}
            let mut user=vec![0;size as usize];
            let mut actual=0;
            output.GetBlob(&MF_MT_USER_DATA,&mut user,Some(&mut actual))?;
            // H EAACWAVEINFO extension is 12 bytes, followed by ASC.
            if actual!=14 || user[12..14]!=config {return Err(Error::from_hresult(E_FAIL))}
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,0)?;
            t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM,0)?;
            t
        };
        Ok(Self{transform,settings,config,pending:Vec::with_capacity(FRAMES*4),submitted:0,failed:false,_runtime:runtime})
    }
    pub fn configuration(&self)->[u8;2]{self.config}
    pub fn input_frames(&self)->u64{self.submitted+(self.pending.len()/4) as u64}

    fn output(&self)->Result<Vec<AacFrame>>{
        drain_transform(&self.transform)?.into_iter().map(|(time,data)|{
            if time<0||data.is_empty(){return Err(Error::from_hresult(E_FAIL))}
            Ok(AacFrame{time_100ns:time,data})
        }).collect()
    }
    fn submit_block(&mut self,block:&[u8])->Result<Vec<AacFrame>>{
        let next=self.submitted.checked_add(FRAMES as u64).ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
        let start=self.settings.boundary(self.submitted)?;
        let end=self.settings.boundary(next)?;
        let sample=create_sample(block,start,end-start)?;
        let mut frames=self.output()?;
        // SAFETY: configured synchronous MFT, input is owned and timestamped.
        unsafe{self.transform.ProcessInput(0,&sample,0)?};
        self.submitted=next;
        frames.extend(self.output()?);
        Ok(frames)
    }
    /// Arbitrary aligned PCM16 chunks; buffers less than one AAC frame between calls.
    /// The per-call limit prevents unbounded buffering.
    pub fn encode(&mut self,pcm:&[u8])->Result<Vec<AacFrame>>{
        if self.failed||pcm.len()%4!=0||pcm.len()>MAX_INPUT{return Err(Error::from_hresult(E_INVALIDARG))}
        let result=self.encode_inner(pcm);
        if result.is_err(){self.failed=true;}
        result
    }
    fn encode_inner(&mut self,mut pcm:&[u8])->Result<Vec<AacFrame>>{
        let mut output=Vec::new();
        while !pcm.is_empty(){
            let take=(FRAMES*4-self.pending.len()).min(pcm.len());
            self.pending.extend_from_slice(&pcm[..take]);
            pcm=&pcm[take..];
            if self.pending.len()==FRAMES*4{
                let mut block=std::mem::take(&mut self.pending);
                output.extend(self.submit_block(&block)?);
                block.clear();
                self.pending=block;
            }
        }
        Ok(output)
    }
    /// Zero-pad at most 1023 frames, then drain all delayed compressed output.
    pub fn finish(mut self)->Result<Vec<AacFrame>>{
        if self.failed{return Err(Error::from_hresult(E_FAIL))}
        let mut output=Vec::new();
        if !self.pending.is_empty(){
            let mut block=std::mem::take(&mut self.pending);
            block.resize(FRAMES*4,0);
            output.extend(self.submit_block(&block)?);
        }
        // SAFETY: initialized synchronous transform; no concurrent input.
        unsafe{
            self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM,0)?;
            self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN,0)?;
        }
        output.extend(self.output()?);
        Ok(output)
    }
}
impl Drop for AacEncoder{
    fn drop(&mut self){
        // SAFETY: transform is alive and runtime is still initialized.
        unsafe{
            let _=self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH,0);
            let _=self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING,0);
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn native_aac_accepts_fragmented_pcm_and_drains(){
        let settings=AudioSettings{sample_rate:48_000,channels:2,bytes_per_second:16_000};
        let mut encoder=AacEncoder::new(settings).unwrap();
        assert_eq!(encoder.configuration(),[0x11,0x90]);
        assert!(encoder.encode(&[0;3]).is_err());
        let mut output=Vec::new();
        for _ in 0..30{output.extend(encoder.encode(&[0;1600*4]).unwrap());}
        assert_eq!(encoder.input_frames(),48_000);
        output.extend(encoder.finish().unwrap());
        assert!((46..=50).contains(&output.len()));
        assert!(output.windows(2).all(|w|w[0].time_100ns<w[1].time_100ns));
        assert!(output.iter().all(|p|!p.data.is_empty()));
    }
}
