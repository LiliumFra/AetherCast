// SPDX-License-Identifier: GPL-3.0-only
//! Video-only RTMP publishing using the original production protocol client.
use aethercast_portable_core::{flv,rtmp::RtmpClient};
use crate::{encoder::{EncodedFrame,H264Encoder},recording::VideoSettings};

pub struct VideoPublisher {
    client: RtmpClient,
    encoder: H264Encoder,
    last_timestamp: Option<u32>,
    failed: bool,
}
impl VideoPublisher {
    pub fn connect(server:&str,key:&str,settings:VideoSettings)->Result<Self,Box<dyn std::error::Error>>{
        let encoder=H264Encoder::new(settings)?;
        let client=RtmpClient::connect(server,key,false)?;
        Ok(Self{client,encoder,last_timestamp:None,failed:false})
    }
    fn send(&mut self,frames:Vec<EncodedFrame>)->Result<(),Box<dyn std::error::Error>>{
        for frame in frames {
            let ts=u32::try_from(frame.time_100ns/10_000)?;
            if self.last_timestamp.is_some_and(|last|ts<last){
                return Err("nonmonotonic H264 timestamp".into());
            }
            let unit=frame.access_unit;
            let packet=flv::video_frame_track(unit.data.len(),unit.keyframe,ts,0,false,0,|out|{
                out.extend_from_slice(&unit.data);true
            }).ok_or("AVC frame exceeds FLV message size")?;
            if let Some(config)=unit.configuration {
                let mut header=flv::video_sequence_header_track(&config,false,0);
                header.ts_ms=ts;
                self.client.queue_media(&header);
            }
            self.client.queue_media(&packet);
            self.client.flush_pending()?;
            self.last_timestamp=Some(ts);
        }
        self.client.poll_incoming()?;
        Ok(())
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
    /// Drain and close. No reconnect yet: the caller must create a new session.
    pub fn finish(self)->Result<(),Box<dyn std::error::Error>>{
        if self.failed{return Err("publishing session failed".into())}
        let Self{client,encoder,last_timestamp,..}=self;
        let frames=encoder.finish()?;
        // Keep final packet writing separate from the consumed encoder.
        let mut client=client;
        let mut previous=last_timestamp;
        for frame in frames{
            let ts=u32::try_from(frame.time_100ns/10_000)?;
            if previous.is_some_and(|p|ts<p){return Err("nonmonotonic H264 timestamp".into())}
            let unit=frame.access_unit;
            let packet=flv::video_frame_track(unit.data.len(),unit.keyframe,ts,0,false,0,|out|{
                out.extend_from_slice(&unit.data);true
            }).ok_or("AVC frame exceeds FLV message size")?;
            if let Some(config)=unit.configuration{
                let mut header=flv::video_sequence_header_track(&config,false,0);
                header.ts_ms=ts;
                client.queue_media(&header);
            }
            client.queue_media(&packet);
            client.flush_pending()?;
            previous=Some(ts);
        }
        if previous.is_none(){return Err("no video access units published".into())}
        client.poll_incoming()?;
        client.close();
        Ok(())
    }
}
