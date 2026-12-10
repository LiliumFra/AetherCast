// SPDX-License-Identifier: GPL-3.0-only
//! Explicit local diagnostics for window capture, GPU processing, hardware MFTs.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_windows_platform::{adapters,codec_probe::{hardware_encoders,Codec},gpu_video::{GpuCompositor,GpuLayer},hardware_encoder::HardwareEncoder,recording::VideoSettings,window_capture::WindowCapture,windows_list::windows};
    use std::time::{Duration,Instant};
    let args:Vec<_>=std::env::args().skip(1).collect();
    let devices=adapters()?;
    let candidates=hardware_encoders(Codec::H264)?;
    if args.is_empty(){
        for (i,d) in devices.iter().enumerate(){println!("GPU {i}: {} software={}",d.name,d.software)}
        for (i,c) in candidates.iter().enumerate(){println!("H264 {i}: {:?} {:?}",c.name,c.clsid)}
        println!("Usage: native_video --windows | --window <window-index> <gpu-index> | --gpu <gpu-index> [h264-index]");
        return Ok(())
    }
    if args==["--windows"]{
        for (i,w) in windows()?.iter().enumerate(){println!("{i}: {}",w.title.escape_debug())}
        return Ok(())
    }
    if args.len()==3&&args[0]=="--window"{
        let w=windows()?;
        let index:usize=args[1].parse()?;
        let gpu:usize=args[2].parse()?;
        let mut capture=WindowCapture::open_video(w.get(index).ok_or("invalid window")?,devices.get(gpu).ok_or("invalid GPU")?.luid)?;
        let end=Instant::now()+Duration::from_secs(5);
        let mut frames=0;
        while Instant::now()<end{
            if capture.next_frame()?.is_some(){
                let surface=capture.latest_gpu_nv12()?;
                if frames==0{println!("NV12 dimensions: {:?}",surface.dimensions())}
                frames+=1;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if frames==0{return Err("no window frames".into())}
        println!("{frames} window updates, no pixels saved or sent");
        return Ok(())
    }
    if !(2..=3).contains(&args.len())||args[0]!="--gpu"{return Err("invalid arguments".into())}
    let index:usize=args[1].parse()?;
    let adapter=devices.get(index).ok_or("invalid GPU")?;
    if adapter.software{return Err("select a non-software adapter".into())}
    let mut compositor=GpuCompositor::open(adapter.luid)?;
    let mut a=vec![0u8;320*240*4];let mut b=a.clone();
    for p in a.chunks_exact_mut(4){p.copy_from_slice(&[50,80,200,255])}
    for p in b.chunks_exact_mut(4){p.copy_from_slice(&[220,100,40,255])}
    let a=compositor.upload_bgra(320,240,&a)?;
    let b=compositor.upload_bgra(320,240,&b)?;
    let layers=[GpuLayer{texture:&a,destination:(0,0,320,240),opacity:1.0},GpuLayer{texture:&b,destination:(80,60,240,180),opacity:0.5}];
    let composed=compositor.compose_bgra(320,240,&layers)?;
    let surface=compositor.convert_nv12(&composed)?;
    println!("GPU composition and NV12 allocation: {:?}",surface.dimensions());
    if args.len()==3{
        let index:usize=args[2].parse()?;
        let clsid=candidates.get(index).and_then(|c|c.clsid).ok_or("invalid H264 candidate")?;
        let settings=VideoSettings{width:320,height:240,fps:30,bitrate:500_000,allow_hardware:true};
        let mut encoder=HardwareEncoder::open_for_surface(clsid,settings,&surface)?;
        let mut packets=encoder.encode_surface(&surface)?;
        for _ in 1..30{
            let frame=compositor.convert_nv12(&composed)?;
            packets.extend(encoder.encode_surface(&frame)?);
        }
        packets.extend(encoder.finish()?);
        if packets.len()!=30||packets.iter().any(|p|p.annex_b.is_empty()){
            return Err("unexpected hardware output count".into())
        }
        println!("Selected MFT {clsid:?}: {} compressed packets, {} bytes",packets.len(),packets.iter().map(|p|p.annex_b.len()).sum::<usize>());
    }
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
