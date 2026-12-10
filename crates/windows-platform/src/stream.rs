// SPDX-License-Identifier: GPL-3.0-only
//! Audio/video RTMP publishing using the original transport and a bounded queue.
use aethercast_portable_core::{flv,packet_interleave::Interleaver,rtmp::RtmpClient};
use crate::{aac::{AacEncoder,AacFrame},encoder::{EncodedFrame,H264Encoder},recording::{AudioSettings,VideoSettings},hardware_encoder::{HardwareEncoder,HardwarePacket},gpu_video::Nv12Surface,avc::AvcPacketizer};
use windows::core::GUID;
type Result<T> = std::result::Result<T,Box<dyn std::error::Error>>;

enum VideoEncoder {
    Software(H264Encoder),
    Hardware{encoder:HardwareEncoder,packetizer:AvcPacketizer},
}
fn packetize_hardware(packetizer:&mut AvcPacketizer,packets:Vec<HardwarePacket>)->Result<Vec<EncodedFrame>>{
    let mut frames=Vec::new();
    for packet in packets{
        if packet.time_100ns<0{return Err("negative hardware timestamp".into())}
        if let Some(access_unit)=packetizer.packetize(&packet.annex_b).map_err(|e|format!("hardware AVC output: {e:?}"))?{
            frames.push(EncodedFrame{time_100ns:packet.time_100ns,access_unit});
        }
    }
    Ok(frames)
}
impl VideoEncoder{
    fn encode(&mut self,data:&[u8])->Result<Vec<EncodedFrame>>{
        match self{
            Self::Software(e)=>Ok(e.encode(data)?),
            Self::Hardware{encoder,packetizer}=>packetize_hardware(packetizer,encoder.encode(data)?),
        }
    }
    fn encode_surface(&mut self,surface:&Nv12Surface)->Result<Vec<EncodedFrame>>{
        match self{
            Self::Software(_)=>Err("GPU surface requires explicit hardware encoder".into()),
            Self::Hardware{encoder,packetizer}=>packetize_hardware(packetizer,encoder.encode_surface(surface)?),
        }
    }
    fn finish(self)->Result<Vec<EncodedFrame>>{
        match self{
            Self::Software(e)=>Ok(e.finish()?),
            Self::Hardware{encoder,mut packetizer}=>packetize_hardware(&mut packetizer,encoder.finish()?),
        }
    }
}

pub struct VideoPublisher {
    client:RtmpClient,
    encoder:VideoEncoder,
    audio:Option<AacEncoder>,
    audio_rate:u32,
    queue:Interleaver,
    seen_video:bool,
    seen_audio:bool,
    failed:bool,
}
impl VideoPublisher{
    pub fn connect(server:&str,key:&str,settings:VideoSettings)->Result<Self>{
        Self::connect_with_audio(server,key,settings,None)
    }
    pub fn connect_with_audio(server:&str,key:&str,settings:VideoSettings,audio:Option<AudioSettings>)->Result<Self>{
        let encoder=VideoEncoder::Software(H264Encoder::new(settings)?);
        Self::connect_inner(server,key,encoder,audio)
    }
    /// Explicit hardware choice; no implicit software fallback. First frame is
    /// used to validate device/format only and must be submitted separately.
    pub fn connect_hardware(server:&str,key:&str,settings:VideoSettings,clsid:GUID,first_surface:Option<&Nv12Surface>,audio:Option<AudioSettings>)->Result<Self>{
        let encoder=match first_surface{
            Some(surface)=>HardwareEncoder::open_for_surface(clsid,settings,surface)?,
            None=>HardwareEncoder::open(clsid,settings)?,
        };
        let mut packetizer=AvcPacketizer::default();
        if let Some(header)=encoder.sequence_header()?{
            packetizer.ingest_header(&header).map_err(|e|format!("hardware AVC configuration: {e:?}"))?;
        }
        Self::connect_inner(server,key,VideoEncoder::Hardware{encoder,packetizer},audio)
    }
    fn connect_inner(server:&str,key:&str,encoder:VideoEncoder,audio:Option<AudioSettings>)->Result<Self>{
        let audio_rate=audio.map_or(48_000,|s|s.sample_rate);
        let audio=audio.map(AacEncoder::new).transpose()?;
        let queue=Interleaver::new(audio.is_some());
        let client=RtmpClient::connect(server,key,false)?;
        Ok(Self{client,encoder,audio,audio_rate,queue,seen_video:false,seen_audio:false,failed:false})
    }
    pub fn publish_nv12(&mut self,data:&[u8])->Result<()>{
        if self.failed{return Err("publishing session failed".into())}
        let result=(||{
            let frames=self.encoder.encode(data)?;
            enqueue_video(&mut self.queue,&mut self.seen_video,frames)?;
            flush(&mut self.client,&mut self.queue,false)
        })();
        if result.is_err(){self.failed=true;}
        result
    }
    pub fn publish_surface(&mut self,surface:&Nv12Surface)->Result<()>{
        if self.failed{return Err("publishing session failed".into())}
        let result=(||{
            let frames=self.encoder.encode_surface(surface)?;
            enqueue_video(&mut self.queue,&mut self.seen_video,frames)?;
            flush(&mut self.client,&mut self.queue,false)
        })();
        if result.is_err(){self.failed=true;}
        result
    }
    pub fn audio_input_frames(&self)->u64{self.audio.as_ref().map_or(0,AacEncoder::input_frames)}
    pub fn publish_pcm16(&mut self,data:&[u8])->Result<()>{
        if self.failed{return Err("publishing session failed".into())}
        let result=(||{
            let frames=self.audio.as_mut().ok_or("audio not enabled")?.encode(data)?;
            enqueue_audio(&mut self.queue,&mut self.seen_audio,self.audio_rate,frames)?;
            flush(&mut self.client,&mut self.queue,false)
        })();
        if result.is_err(){self.failed=true;}
        result
    }
    /// Drain both encoders before releasing the remaining sorted packets.
    pub fn finish(self)->Result<()>{
        if self.failed{return Err("publishing session failed".into())}
        let Self{mut client,encoder,audio,audio_rate,mut queue,mut seen_video,mut seen_audio,..}=self;
        enqueue_video(&mut queue,&mut seen_video,encoder.finish()?)?;
        if !seen_video{return Err("no video access units published".into())}
        if let Some(audio)=audio{
            enqueue_audio(&mut queue,&mut seen_audio,audio_rate,audio.finish()?)?;
            if !seen_audio{return Err("no audio access units published".into())}
        }
        flush(&mut client,&mut queue,true)?;
        client.close();Ok(())
    }
}
fn push(queue:&mut Interleaver,packet:flv::MediaPacket)->Result<()>{
    queue.push(packet).map_err(|e|format!("media queue: {e:?}").into())
}
fn enqueue_video(queue:&mut Interleaver,seen:&mut bool,frames:Vec<EncodedFrame>)->Result<()>{
    for frame in frames{
        if frame.time_100ns<0{return Err("negative media timestamp".into())}
        let ts=u32::try_from(frame.time_100ns/10_000)?;
        let unit=frame.access_unit;
        let packet=flv::video_frame_track(unit.data.len(),unit.keyframe,ts,0,false,0,|out|{
            out.extend_from_slice(&unit.data);true
        }).ok_or("AVC frame exceeds FLV message size")?;
        if let Some(config)=unit.configuration{
            let mut header=flv::video_sequence_header_track(&config,false,0);
            header.ts_ms=ts;push(queue,header)?;
        }else if !*seen{return Err("missing initial AVC configuration".into())}
        push(queue,packet)?;*seen=true;
    }
    Ok(())
}
fn enqueue_audio(queue:&mut Interleaver,seen:&mut bool,rate:u32,frames:Vec<AacFrame>)->Result<()>{
    for frame in frames{
        let ts=u32::try_from(frame.time_100ns/10_000)?;
        if frame.data.is_empty()||frame.data.len()>0xFF_FFFD{return Err("invalid AAC packet size".into())}
        if !*seen{
            let mut header=flv::header_at_rate(flv::audio_sequence_header(),rate);
            header.ts_ms=ts;push(queue,header)?;
        }
        push(queue,flv::audio_frame_track(&frame.data,ts,0))?;*seen=true;
    }
    Ok(())
}
fn flush(client:&mut RtmpClient,queue:&mut Interleaver,finished:bool)->Result<()>{
    while let Some(packet)=queue.pop(finished){
        client.queue_media(&packet);
        client.flush_pending()?;
    }
    if queue.pending_span_ms()>2000{
        return Err(std::io::Error::new(std::io::ErrorKind::TimedOut,"media queue exceeded 2 seconds").into())
    }
    client.poll_incoming()?;Ok(())
}
