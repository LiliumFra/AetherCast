// SPDX-License-Identifier: GPL-3.0-only
//! Audio/video RTMP publishing using the original production protocol client.
use aethercast_portable_core::{flv,rtmp::RtmpClient};
use crate::{aac::{AacEncoder,AacFrame},encoder::{EncodedFrame,H264Encoder},recording::{AudioSettings,VideoSettings}};

pub struct VideoPublisher {
    client: RtmpClient,
    encoder: H264Encoder,
    last_timestamp: Option<u32>,
    audio: Option<AacEncoder>,
    audio_rate: u32,
    last_audio_timestamp: Option<u32>,
    failed: bool,
}
impl VideoPublisher {
    pub fn connect(server:&str,key:&str,settings:VideoSettings)->Result<Self,Box<dyn std::error::Error>>{
        Self::connect_with_audio(server,key,settings,None)
    }
    pub fn connect_with_audio(server:&str,key:&str,settings:VideoSettings,audio:Option<AudioSettings>)->Result<Self,Box<dyn std::error::Error>>{
        let encoder=H264Encoder::new(settings)?;
        let audio_rate=audio.map_or(48_000,|s|s.sample_rate);
        let audio=audio.map(AacEncoder::new).transpose()?;
        let client=RtmpClient::connect(server,key,false)?;
        Ok(Self{client,encoder,last_timestamp:None,audio,audio_rate,last_audio_timestamp:None,failed:false})
    }
    fn send(&mut self,frames:Vec<EncodedFrame>)->Result<(),Box<dyn std::error::Error>>{
        send_frames(&mut self.client,&mut self.last_timestamp,frames)
    }
    pub fn publish_nv12(&mut self,data:&[u8])->Result<(),Box<dyn std::error::Error>>{
        if self.failed{return Err("publishing session failed".into())}
        let result=(||{
            let frames=self.encoder.encode(data)?;
            self.send(frames)
        })();
        if result.is_err(){self.failed=true;}
        result
    }
    pub fn audio_input_frames(&self)->u64{
        self.audio.as_ref().map_or(0,AacEncoder::input_frames)
    }
    pub fn publish_pcm16(&mut self,data:&[u8])->Result<(),Box<dyn std::error::Error>>{
        if self.failed{return Err("publishing session failed".into())}
        let result=(||{
            let encoder=self.audio.as_mut().ok_or("audio not enabled")?;
            let frames=encoder.encode(data)?;
            send_audio(&mut self.client,&mut self.last_audio_timestamp,self.audio_rate,frames)
        })();
        if result.is_err(){self.failed=true;}
        result
    }
    /// Drain and close. No reconnect yet: the caller must create a new session.
    pub fn finish(self)->Result<(),Box<dyn std::error::Error>>{
        if self.failed{return Err("publishing session failed".into())}
        let Self{client,encoder,last_timestamp,audio,audio_rate,last_audio_timestamp,..}=self;
        let frames=encoder.finish()?;
        let mut client=client;
        let mut previous=last_timestamp;
        send_frames(&mut client,&mut previous,frames)?;
        if previous.is_none(){return Err("no video access units published".into())}
        if let Some(audio)=audio{
            let mut previous=last_audio_timestamp;
            send_audio(&mut client,&mut previous,audio_rate,audio.finish()?)?;
            if previous.is_none(){return Err("no audio access units published".into())}
        }
        client.close();
        Ok(())
    }
}

fn send_frames(client:&mut RtmpClient,last_timestamp:&mut Option<u32>,frames:Vec<EncodedFrame>)->Result<(),Box<dyn std::error::Error>>{
        for frame in frames {
            let ts=u32::try_from(frame.time_100ns/10_000)?;
            if last_timestamp.is_some_and(|last|ts<last){
                return Err("nonmonotonic H264 timestamp".into());
            }
            let unit=frame.access_unit;
            let packet=flv::video_frame_track(unit.data.len(),unit.keyframe,ts,0,false,0,|out|{
                out.extend_from_slice(&unit.data);true
            }).ok_or("AVC frame exceeds FLV message size")?;
            if let Some(config)=unit.configuration {
                let mut header=flv::video_sequence_header_track(&config,false,0);
                header.ts_ms=ts;
                client.queue_media(&header);
            }
            client.queue_media(&packet);
            client.flush_pending()?;
            *last_timestamp=Some(ts);
        }
        client.poll_incoming()?;
        Ok(())
}

fn send_audio(client:&mut RtmpClient,last:&mut Option<u32>,rate:u32,frames:Vec<AacFrame>)->Result<(),Box<dyn std::error::Error>>{
    for frame in frames{
        let ts=u32::try_from(frame.time_100ns/10_000)?;
        if last.is_some_and(|p|ts<p)||frame.data.len()>0xFF_FFFD{
            return Err("invalid AAC timestamp or packet size".into())
        }
        if last.is_none(){
            let mut header=flv::header_at_rate(flv::audio_sequence_header(),rate);
            header.ts_ms=ts;
            client.queue_media(&header);
        }
        client.queue_media(&flv::audio_frame_track(&frame.data,ts,0));
        client.flush_pending()?;
        *last=Some(ts);
    }
    client.poll_incoming()?;
    Ok(())
}
