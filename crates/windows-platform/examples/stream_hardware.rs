// SPDX-License-Identifier: GPL-3.0-only
//! Synthetic GPU-to-H264-to-RTMP diagnostic. Explicit localhost only.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_windows_platform::{adapters,codec_probe::{hardware_encoders,Codec},gpu_video::{GpuCompositor,GpuLayer},recording::{VideoSettings,AudioSettings},stream::VideoPublisher};
    use std::time::{Duration,Instant};
    let devices=adapters()?;
    let codecs=hardware_encoders(Codec::H264)?;
    let args:Vec<_>=std::env::args().skip(1).collect();
    if args.is_empty(){
        for (i,d) in devices.iter().enumerate(){println!("GPU {i}: {} software={}",d.name,d.software)}
        for (i,c) in codecs.iter().enumerate(){println!("H264 {i}: {:?}",c.name)}
        println!("Usage: stream_hardware <gpu-index> <h264-index> <seconds:1-60> [local-port]");
        return Ok(())
    }
    if !(3..=4).contains(&args.len()){return Err("invalid arguments".into())}
    let device=devices.get(args[0].parse::<usize>()?).ok_or("invalid GPU")?;
    if device.software{return Err("physical GPU required".into())}
    let clsid=codecs.get(args[1].parse::<usize>()?).and_then(|c|c.clsid).ok_or("invalid encoder")?;
    let seconds:u32=args[2].parse()?;
    let port:u16=args.get(3).map(|s|s.parse()).transpose()?.unwrap_or(1935);
    if !(1..=60).contains(&seconds)||port==0{return Err("invalid duration or port".into())}
    let video=VideoSettings{width:320,height:240,fps:30,bitrate:500_000,allow_hardware:true};
    let audio=AudioSettings{sample_rate:48_000,channels:2,bytes_per_second:16_000};
    let mut compositor=GpuCompositor::open(device.luid)?;
    let mut background=vec![0u8;320*240*4];let mut marker=background.clone();
    for p in background.chunks_exact_mut(4){p.copy_from_slice(&[45,80,150,255])}
    for p in marker.chunks_exact_mut(4){p.copy_from_slice(&[220,180,20,255])}
    let background=compositor.upload_bgra(320,240,&background)?;
    let marker=compositor.upload_bgra(320,240,&marker)?;
    let first=compositor.convert_nv12(&background)?;
    let mut publisher=VideoPublisher::connect_hardware(&format!("rtmp://127.0.0.1:{port}/live"),"aethercast-hardware",video,clsid,Some(&first),Some(audio))?;
    let mut pcm=Vec::with_capacity(6400);
    let start=Instant::now();
    for i in 0..u64::from(seconds)*30{
        let tick=start+Duration::from_nanos(i*1_000_000_000/30);
        if let Some(delay)=tick.checked_duration_since(Instant::now()){std::thread::sleep(delay)}
        let x=(i%280) as i32;
        let layers=[GpuLayer{texture:&background,destination:(0,0,320,240),opacity:1.0},GpuLayer{texture:&marker,destination:(x,100,x+40,140),opacity:1.0}];
        let scene=compositor.compose_bgra(320,240,&layers)?;
        let surface=compositor.convert_nv12(&scene)?;
        publisher.publish_surface(&surface)?;
        pcm.clear();
        for j in 0..1600{
            let t=(i*1600+j) as f64/48_000.0;
            let s=(2048.0*(t*440.0*std::f64::consts::TAU).sin()) as i16;
            pcm.extend_from_slice(&s.to_le_bytes());pcm.extend_from_slice(&s.to_le_bytes());
        }
        publisher.publish_pcm16(&pcm)?;
        if Instant::now().saturating_duration_since(tick)>Duration::from_secs(2){return Err("pipeline fell behind".into())}
    }
    publisher.finish()?;
    println!("Synthetic hardware H264 and AAC submitted to local RTMP server; playback must be verified separately.");
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
