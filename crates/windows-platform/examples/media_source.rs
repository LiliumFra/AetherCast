// SPDX-License-Identifier: GPL-3.0-only
//! Explicit camera or file decode diagnostics; no images saved or transmitted.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_windows_platform::video_source::{cameras,VideoSource,ReadFrame};
    use std::path::Path;
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.is_empty(){
        for (i,camera) in cameras()?.iter().enumerate(){println!("{i}: {}",camera.name.escape_debug())}
        println!("Usage: media_source --camera <index> | --file <path>");
        return Ok(())
    }
    if args.len()!=2{return Err("invalid arguments".into())}
    let mut source=if args[0]=="--camera"{
        let index:usize=args[1].to_str().ok_or("invalid index")?.parse()?;
        let devices=cameras()?;
        VideoSource::open_camera(devices.get(index).ok_or("invalid camera index")?)?
    }else if args[0]=="--file"{
        VideoSource::open_file(Path::new(&args[1]))?
    }else{return Err("unknown source type".into())};
    println!("Negotiated format: {:?}",source.format());
    let mut frames=0;let mut bytes=0u64;let mut gaps=0;let mut last=None;
    for _ in 0..120{
        match source.read()?{
            ReadFrame::Frame(frame)=>{
                if last.is_some_and(|t|frame.time_100ns<t){return Err("nonmonotonic source timestamp".into())}
                last=Some(frame.time_100ns);
                frames+=1;bytes+=frame.nv12.len() as u64;
                if frames==30{break}
            }
            ReadFrame::Gap=>gaps+=1,
            ReadFrame::End=>break,
        }
    }
    if frames==0{return Err("no decoded frames".into())}
    println!("{frames} frames, {bytes} decoded bytes, {gaps} gaps, no media saved or sent");
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
