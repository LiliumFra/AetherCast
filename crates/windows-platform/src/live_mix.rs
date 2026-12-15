// SPDX-License-Identifier: GPL-3.0-only
//! Explicit, time-aligned WASAPI multi-endpoint capture at a fixed 48 kHz.
//! Missing or late samples are silence. No adaptive drift correction.
use std::collections::VecDeque;
use windows::core::{Error,Result};
use windows::Win32::Foundation::E_INVALIDARG;
use aethercast_portable_core::{audio_timeline::packet_span,audio_mix::{Track,mix_stereo}};
use crate::{audio::{AudioCapture,AudioEndpoint,Pcm16Converter},clock::QpcClock};

const RATE:u32=48_000;
const MAX_AHEAD:u64=96_000;
const MAX_BLOCK:usize=4800;
const MAX_TRACKS:usize=8;
fn ingestion_horizon(written:u64)->u64{written.saturating_add(MAX_AHEAD)}

// Explicit gap entries and received zero samples sound identical; only the
// former count as missing source frames when emitted.
type QueuedFrame = Option<[i16; 2]>;

fn next_source_frame(queue: &mut VecDeque<QueuedFrame>, missing: &mut u64) -> [i16; 2] {
    queue.pop_front().flatten().unwrap_or_else(|| {
        *missing = missing.saturating_add(1);
        [0; 2]
    })
}

// Endpoint count is bounded by open(); avoid allocating a Vec on every block.
fn stack_tracks<'a>(
    tracks: impl Iterator<Item = Track<'a>>,
) -> Option<([Track<'a>; MAX_TRACKS], usize)> {
    let mut slots = [const {
        Track {
            pcm: &[],
            channels: 2,
            gain_permille: 0,
        }
    }; MAX_TRACKS];
    let mut count = 0;
    for track in tracks {
        *slots.get_mut(count)? = track;
        count += 1;
    }
    Some((slots, count))
}

struct Source{
    capture:AudioCapture,converter:Pcm16Converter,channels:u16,gain:u16,
    // Aligned to Mixer::written. Gaps are explicitly zero-filled.
    queue:VecDeque<QueuedFrame>,
    decoded:Vec<u8>,block:Vec<i16>,
}
#[derive(Default,Debug,Clone,Copy)]
pub struct MixStats{pub missing_timestamps:u64,pub discontinuities:u64,pub late_or_outside_packets:u64,pub missing_source_frames:u64}
pub struct LiveMixer{
    sources:Vec<Source>,clock:QpcClock,origin:u64,written:u64,latency_frames:u64,
    mixed:Vec<i16>,stats:MixStats,
}
impl LiveMixer{
    /// Open only the supplied endpoints. Rates other than 48 kHz and more
    /// than two channels are rejected, not implicitly converted.
    pub fn open(endpoints:&[(AudioEndpoint,u16)],latency_ms:u32)->Result<Self>{
        if endpoints.is_empty()||endpoints.len()>MAX_TRACKS||!(20..=500).contains(&latency_ms){return Err(Error::from_hresult(E_INVALIDARG))}
        let mut sources=Vec::new();
        for (i,(endpoint,gain)) in endpoints.iter().enumerate(){
            if *gain>4000||endpoints[..i].iter().any(|(previous,_)|previous.id==endpoint.id){
                return Err(Error::from_hresult(E_INVALIDARG))
            }
            let capture=AudioCapture::open(endpoint)?;
            let format=capture.format();
            if format.sample_rate!=RATE||![1,2].contains(&format.channels){return Err(Error::from_hresult(E_INVALIDARG))}
            let channels=format.channels;
            let converter=Pcm16Converter::new(format)?;
            sources.push(Source{capture,converter,channels,gain:*gain,queue:VecDeque::new(),decoded:Vec::new(),block:Vec::new()});
        }
        let clock=QpcClock::new()?;
        let origin=clock.now_100ns()?;
        Ok(Self{sources,clock,origin,written:0,latency_frames:u64::from(latency_ms)*48,mixed:Vec::new(),stats:Default::default()})
    }
    /// Rebase after a connection is established, discarding buffered preroll.
    /// The next packet's QPC determines which samples belong to the new epoch.
    pub fn restart_timeline(&mut self)->Result<()>{
        self.origin=self.clock.now_100ns()?;
        self.written=0;
        for source in &mut self.sources{source.queue.clear();}
        Ok(())
    }
    pub fn frames_written(&self)->u64{self.written}
    pub fn stats(&self)->MixStats{self.stats}
    /// Drain bounded packets and append one ready block of interleaved stereo
    /// PCM16. Delay the output to give independent endpoints time to arrive.
    /// A zero-length result means the next block is not due yet. The limit
    /// caps emission, not packet ingestion; it may advance between calls.
    pub fn poll(&mut self,limit:u64,out:&mut Vec<u8>)->Result<usize>{
        out.clear();
        let now=self.clock.now_100ns()?;
        let elapsed=u64::try_from(u128::from(now.saturating_sub(self.origin))*u128::from(RATE)/10_000_000)
            .map_err(|_|Error::from_hresult(E_INVALIDARG))?;
        // The output limit may advance every video tick. Keep future samples
        // inside the bounded queue instead of losing their packet tails.
        let horizon=ingestion_horizon(self.written);
        if elapsed.saturating_sub(self.written)>MAX_AHEAD+self.latency_frames{return Err(Error::from_hresult(E_INVALIDARG))}
        for source in &mut self.sources{
            for _ in 0..64{
                let Some(packet)=source.capture.next_packet()? else{break};
                if packet.discontinuity{self.stats.discontinuities=self.stats.discontinuities.saturating_add(1);}
                let Some(time)=packet.qpc_100ns else{
                    self.stats.missing_timestamps=self.stats.missing_timestamps.saturating_add(1);continue
                };
                let queued_end=self.written.saturating_add(source.queue.len() as u64);
                let Some(span)=packet_span(self.origin,time,RATE,packet.frames,queued_end,horizon) else{
                    self.stats.late_or_outside_packets=self.stats.late_or_outside_packets.saturating_add(1);continue
                };
                source.converter.convert(&packet,&mut source.decoded)?;
                let align=usize::from(source.channels)*2;
                let offset=span.skip as usize*align;
                let size=span.frames as usize*align;
                let pcm=source.decoded.get(offset..offset+size).ok_or_else(||Error::from_hresult(E_INVALIDARG))?;
                source.queue.resize((span.begin-self.written) as usize,None);
                for bytes in pcm.chunks_exact(align){
                    let l=i16::from_le_bytes([bytes[0],bytes[1]]);
                    let r=if source.channels==2{i16::from_le_bytes([bytes[2],bytes[3]])}else{l};
                    source.queue.push_back(Some([l,r]));
                }
            }
        }
        let due=elapsed.saturating_sub(self.latency_frames).min(limit);
        let count=due.saturating_sub(self.written).min(MAX_BLOCK as u64) as usize;
        if count==0{return Ok(0)}
        for source in &mut self.sources{
            source.block.clear();source.block.reserve(count*2);
            for _ in 0..count{
                let frame=next_source_frame(&mut source.queue,&mut self.stats.missing_source_frames);
                source.block.extend_from_slice(&frame);
            }
        }
        let (tracks, track_count) = stack_tracks(self.sources.iter().map(|source| Track {
            pcm: &source.block,
            channels: 2,
            gain_permille: source.gain,
        }))
        .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        mix_stereo(&tracks[..track_count], count, &mut self.mixed)
            .map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        out.reserve(count*4);
        for &sample in &self.mixed{out.extend_from_slice(&sample.to_le_bytes());}
        self.written+=count as u64;
        Ok(count)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn stack_descriptors_mix_identically_to_heap_descriptors() {
        let samples = [[20_000, -20_000, 12_000, -3_000]; MAX_TRACKS];
        for count in 0..=MAX_TRACKS {
            let input = || {
                samples[..count].iter().enumerate().map(|(i, pcm)| Track {
                    pcm,
                    channels: 2,
                    gain_permille: (i as u16 + 1) * 500,
                })
            };
            let (tracks, used) = stack_tracks(input()).unwrap();
            assert_eq!(used, count);
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            mix_stereo(&tracks[..used], 2, &mut actual).unwrap();
            mix_stereo(&input().collect::<Vec<_>>(), 2, &mut expected).unwrap();
            assert_eq!(actual, expected);
        }

        let excess = (0..=MAX_TRACKS).map(|_| Track {
            pcm: &[0, 0],
            channels: 2,
            gain_permille: 1000,
        });
        assert!(stack_tracks(excess).is_none());
    }

    #[test]
    fn gap_and_device_silence_are_different() {
        let mut queue: VecDeque<QueuedFrame> = VecDeque::new();
        queue.resize(2, None);
        queue.push_back(Some([0,0]));
        queue.push_back(Some([123,-321]));
        let mut count = 0;
        let frames = [next_source_frame(&mut queue,&mut count), next_source_frame(&mut queue,&mut count),
          next_source_frame(&mut queue,&mut count),next_source_frame(&mut queue,&mut count),next_source_frame(&mut queue,&mut count)];
        assert_eq!(frames,[[0,0],[0,0],[0,0],[123,-321],[0,0]]);
        assert_eq!(count,3);
        count = u64::MAX;
        assert_eq!(next_source_frame(&mut queue,&mut count),[0,0]);
        assert_eq!(count,u64::MAX);
    }

    #[test]
    fn output_limit_does_not_discard_future_packet_tail(){
        // A 20 ms packet overlaps a 10 ms output limit. Ingest the full
        // packet now, retaining the latter half for the next output tick.
        let span=packet_span(0,0,RATE,960,0,ingestion_horizon(0)).unwrap();
        assert_eq!(span.begin,0);
        assert_eq!(span.frames,960);
        assert_eq!(span.frames as u64-480,480);
        assert_eq!(ingestion_horizon(u64::MAX-1),u64::MAX);
    }
}
