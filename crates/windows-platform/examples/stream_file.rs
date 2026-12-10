// SPDX-License-Identifier: GPL-3.0-only
//! Explicit file-to-local-RTMP diagnostic with timestamp-aware 30 fps playback.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_portable_core::playback_clock::PlaybackClock;
    use aethercast_windows_platform::{video_source::{VideoSource,ReadFrame,VideoFrame},recording::VideoSettings,stream::VideoPublisher};
    use std::{path::Path,time::{Duration,Instant}};
    use windows::Win32::Media::MediaFoundation::{MFVideoTransferMatrix_BT709,MFNominalRange_16_235};
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.is_empty(){
        println!("Usage: stream_file <video-file> <maximum-seconds:1-60> [local-port]");
        return Ok(())
    }
    if !(2..=3).contains(&args.len()){return Err("invalid arguments".into())}
    let seconds:u64=args[1].to_str().ok_or("invalid duration")?.parse()?;
    let port:u16=args.get(2).map(|p|p.to_str().ok_or("invalid port")?.parse().map_err(|_|"invalid port")).transpose()?.unwrap_or(1935);
    if !(1..=60).contains(&seconds)||port==0{return Err("invalid duration or port".into())}
    let mut reader=VideoSource::open_file(Path::new(&args[0]))?;
    let mut clock=PlaybackClock::new(30).map_err(|e|format!("{e:?}"))?;
    fn next(reader:&mut VideoSource,clock:&mut PlaybackClock)->Result<Option<(u64,VideoFrame)>,Box<dyn std::error::Error>>{
        for _ in 0..256{
            match reader.read()?{
                ReadFrame::Gap=>continue,
                ReadFrame::End=>return Ok(None),
                ReadFrame::Frame(frame)=>{
                    let tick=clock.frame_tick(frame.time_100ns).map_err(|e|format!("{e:?}"))?;
                    return Ok(Some((tick,frame)))
                }
            }
        }
        Err("too many consecutive source gaps".into())
    }
    let (_,mut current)=next(&mut reader,&mut clock)?.ok_or("empty video")?;
    let width=current.format.width;let height=current.format.height;
    // Only explicitly identified SDR BT.709 studio-range input matches the
    // encoder's color contract. Do not silently reinterpret other sources.
    fn validate(frame:&VideoFrame,width:u32,height:u32)->Result<(),Box<dyn std::error::Error>>{
        if (frame.format.width,frame.format.height)!=(width,height)||
            frame.format.yuv_matrix!=Some(MFVideoTransferMatrix_BT709.0 as u32)||frame.format.nominal_range!=Some(MFNominalRange_16_235.0 as u32){
            return Err("requires constant-size NV12 with explicit BT.709 limited-range metadata".into())
        }
        Ok(())
    }
    validate(&current,width,height)?;
    let settings=VideoSettings{width,height,fps:30,bitrate:6_000_000,allow_hardware:false};
    let mut upcoming=next(&mut reader,&mut clock)?;
    let mut publisher=VideoPublisher::connect(&format!("rtmp://127.0.0.1:{port}/live"),"aethercast-file",settings)?;
    let start=Instant::now();let mut sent=0u64;
    for tick in 0..seconds*30{
        let mut advanced=0;
        while upcoming.as_ref().is_some_and(|(t,_)|*t<=tick){
            let (_,frame)=upcoming.take().ok_or("missing frame")?;
            validate(&frame,width,height)?;
            current=frame;
            upcoming=next(&mut reader,&mut clock)?;
            advanced+=1;
            if advanced>=256&&upcoming.as_ref().is_some_and(|(t,_)|*t<=tick){
                return Err("excessive decoded frames at one output tick".into())
            }
        }
        let target=start+Duration::from_nanos(clock.tick_ns(tick).map_err(|e|format!("{e:?}"))?);
        if let Some(wait)=target.checked_duration_since(Instant::now()){std::thread::sleep(wait)}
        publisher.publish_nv12(&current.nv12)?;sent+=1;
        if upcoming.is_none(){break}
        if Instant::now().saturating_duration_since(target)>Duration::from_secs(2){return Err("file playback fell behind".into())}
    }
    publisher.finish()?;
    println!("Submitted {sent} video frames to local RTMP; audio is not selected.");
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
