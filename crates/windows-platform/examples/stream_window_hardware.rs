// SPDX-License-Identifier: GPL-3.0-only
//! Explicit single-window GPU H264 publishing to a local RTMP server.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_windows_platform::{adapters,codec_probe::{hardware_encoders,Codec},recording::VideoSettings,stream::VideoPublisher,window_capture::WindowCapture,windows_list::windows};
    use std::time::{Duration,Instant};
    let args:Vec<_>=std::env::args().skip(1).collect();
    let devices=adapters()?;
    let codecs=hardware_encoders(Codec::H264)?;
    if args.is_empty(){
        for (i,d) in devices.iter().enumerate(){println!("GPU {i}: {} software={}",d.name,d.software)}
        for (i,c) in codecs.iter().enumerate(){println!("H264 {i}: {:?}",c.name)}
        println!("Usage: stream_window_hardware --windows | <window-index> <gpu-index> <h264-index> <seconds:1-60> [local-port]");
        return Ok(())
    }
    if args==["--windows"]{
        for (i,w) in windows()?.iter().enumerate(){println!("{i}: {}",w.title.escape_debug())}
        return Ok(())
    }
    if !(4..=5).contains(&args.len()){return Err("invalid arguments".into())}
    let list=windows()?;
    let selected=list.get(args[0].parse::<usize>()?).ok_or("invalid window index")?;
    let device=devices.get(args[1].parse::<usize>()?).ok_or("invalid GPU index")?;
    if device.software{return Err("non-software adapter required".into())}
    let clsid=codecs.get(args[2].parse::<usize>()?).and_then(|c|c.clsid).ok_or("invalid H264 encoder")?;
    let seconds:u32=args[3].parse()?;
    let port:u16=args.get(4).map(|s|s.parse()).transpose()?.unwrap_or(1935);
    if !(1..=60).contains(&seconds)||port==0{return Err("invalid duration or port".into())}
    let fps = 30;
    let mut capture = WindowCapture::open_video_with_fps_hint(selected, device.luid, fps)?;
    let until=Instant::now()+Duration::from_secs(5);
    loop{
        if capture.next_frame()?.is_some(){break}
        if Instant::now()>=until{return Err("window did not produce a frame".into())}
        std::thread::sleep(Duration::from_millis(5));
    }
    let first=capture.latest_gpu_nv12()?;
    let (width,height)=first.dimensions();
    let settings=VideoSettings{width,height,fps,bitrate:6_000_000,allow_hardware:true};
    let mut publisher=VideoPublisher::connect_hardware(&format!("rtmp://127.0.0.1:{port}/live"),"aethercast-window-hardware",settings,clsid,Some(&first),None)?;
    let start=Instant::now();
    let count=u64::from(seconds)*u64::from(fps);
    for i in 0..count{
        let tick=start+Duration::from_nanos(i*1_000_000_000/u64::from(fps));
        if let Some(wait)=tick.checked_duration_since(Instant::now()){std::thread::sleep(wait)}
        let _=capture.next_frame()?;
        // Allocate an independent NV12 output even on repeated frames:
        // the asynchronous encoder may still retain prior surfaces.
        let surface=capture.latest_gpu_nv12()?;
        if surface.dimensions()!=(width,height){return Err("window resized; start a new publishing session".into())}
        publisher.publish_surface(&surface)?;
        if Instant::now().saturating_duration_since(tick)>Duration::from_secs(2){return Err("GPU or network pipeline fell behind".into())}
    }
    publisher.finish()?;
    println!("Submitted {count} window frames to local RTMP, playback unverified.");
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
