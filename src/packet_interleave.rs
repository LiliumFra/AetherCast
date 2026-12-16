// SPDX-License-Identifier: GPL-3.0-only
//! Bounded, timestamp-ordered two-track queue. Backpressure is an error rather
//! than silent frame loss. Each track must submit nondecreasing timestamps.
use std::collections::VecDeque;
use crate::flv::{MediaPacket,PacketKind};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum QueueError { UnexpectedTrack, Timestamp, Capacity, Finished }
pub struct Interleaver{
    video:VecDeque<MediaPacket>,audio:VecDeque<MediaPacket>,
    last:[Option<u32>;2],bytes:usize,audio_enabled:bool,finished:bool,
}
impl Interleaver{
    pub fn new(audio_enabled:bool)->Self{
        Self{video:VecDeque::new(),audio:VecDeque::new(),last:[None;2],bytes:0,audio_enabled,finished:false}
    }
    pub fn push(&mut self,packet:MediaPacket)->Result<(),QueueError>{
        if self.finished{return Err(QueueError::Finished)}
        let i=match packet.kind{PacketKind::Video=>0,PacketKind::Audio if self.audio_enabled=>1,_=>return Err(QueueError::UnexpectedTrack)};
        if self.last[i].is_some_and(|t|packet.ts_ms<t){return Err(QueueError::Timestamp)}
        let bytes=self.bytes.checked_add(packet.data.len()).ok_or(QueueError::Capacity)?;
        if bytes>32*1024*1024||self.video.len()+self.audio.len()>=2048{return Err(QueueError::Capacity)}
        self.last[i]=Some(packet.ts_ms);self.bytes=bytes;
        if i==0{self.video.push_back(packet)}else{self.audio.push_back(packet)}
        Ok(())
    }
    /// Buffered media duration across both tracks (not network RTT).
    pub fn pending_span_ms(&self)->u32{
        let oldest=self.video.front().into_iter().chain(self.audio.front()).map(|p|p.ts_ms).min();
        let newest=self.video.back().into_iter().chain(self.audio.back()).map(|p|p.ts_ms).max();
        match(oldest,newest){(Some(a),Some(b))=>b.saturating_sub(a),_=>0}
    }
    /// While streaming, hold packets until both tracks can establish order.
    /// Finalization irreversibly closes the input and drains every packet.
    /// The caller must enqueue both encoder tails before starting the drain.
    pub fn pop(&mut self,finished:bool)->Option<MediaPacket>{
        self.finished |= finished;
        let video=self.video.front().map(|p|p.ts_ms);
        let audio=self.audio.front().map(|p|p.ts_ms);
        let packet=match(video,audio){
            (Some(v),Some(a)) if v<=a=>self.video.pop_front(),
            (Some(_),Some(_))=>self.audio.pop_front(),
            (Some(_),None) if self.finished||!self.audio_enabled=>self.video.pop_front(),
            (None,Some(_)) if self.finished=>self.audio.pop_front(),
            _=>None,
        }?;
        self.bytes-=packet.data.len();
        Some(packet)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn packet(kind:PacketKind,ts_ms:u32,header:bool)->MediaPacket{
        MediaPacket{kind,ts_ms,data:vec![1].into(),keyframe:false,header,track:0}
    }
    #[test]
    fn interleave_preserves_track_order_and_headers(){
        let mut q=Interleaver::new(true);
        q.push(packet(PacketKind::Video,0,true)).unwrap();
        q.push(packet(PacketKind::Video,0,false)).unwrap();
        assert!(q.pop(false).is_none());
        q.push(packet(PacketKind::Audio,0,true)).unwrap();
        q.push(packet(PacketKind::Audio,0,false)).unwrap();
        q.push(packet(PacketKind::Video,33,false)).unwrap();
        q.push(packet(PacketKind::Audio,21,false)).unwrap();
        assert!(q.pop(false).unwrap().header);
        assert_eq!(q.pop(false).unwrap().kind,PacketKind::Video);
        assert!(q.pop(false).unwrap().header);
        assert_eq!(q.pop(false).unwrap().ts_ms,0);
        assert_eq!(q.pop(false).unwrap().ts_ms,21);
        assert!(q.pop(false).is_none());
        assert_eq!(q.push(packet(PacketKind::Video,32,false)),Err(QueueError::Timestamp));
        assert_eq!(q.pop(true).unwrap().ts_ms,33);
        assert_eq!(q.push(packet(PacketKind::Video,32,false)),Err(QueueError::Finished));
    }
    #[test]
    fn final_drain_is_irreversible_even_when_one_track_is_absent() {
        let mut q = Interleaver::new(true);
        q.push(packet(PacketKind::Video, 100, false)).unwrap();
        q.push(packet(PacketKind::Video, 133, false)).unwrap();
        assert_eq!(q.pop(true).unwrap().ts_ms, 100);
        assert_eq!(q.push(packet(PacketKind::Audio, 90, false)), Err(QueueError::Finished));
        assert_eq!(q.pop(false).unwrap().ts_ms, 133);
        assert!(q.pop(true).is_none());
        assert!(q.push(packet(PacketKind::Video, 166, false)).is_err());

        let mut empty = Interleaver::new(false);
        assert!(empty.pop(true).is_none());
        assert!(empty.push(packet(PacketKind::Video, 0, false)).is_err());
    }
    #[test]
    fn capacity_is_bounded_and_video_only_never_waits(){
        let mut q=Interleaver::new(true);
        for t in 0..2048{q.push(packet(PacketKind::Video,t,false)).unwrap();}
        assert_eq!(q.push(packet(PacketKind::Video,2048,false)),Err(QueueError::Capacity));
        assert_eq!(q.pending_span_ms(),2047);
        let mut q=Interleaver::new(false);
        q.push(packet(PacketKind::Video,0,false)).unwrap();
        assert!(q.pop(false).is_some());
    }
}
