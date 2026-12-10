// SPDX-License-Identifier: GPL-3.0-only
//! Local still-image + DirectWrite text scene recording. Explicit files only.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_windows_platform::{overlay,recording::{Mp4Recorder,VideoSettings}};
    use aethercast_portable_core::{scene_compose::compose,pixel_conversion::bgra_to_nv12};
    use std::path::Path;
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.is_empty(){
        println!("Usage: record_scene <image-file> <new-output.mp4> <text> <seconds:1-10>");
        return Ok(())
    }
    if args.len()!=4{return Err("invalid arguments".into())}
    let seconds:u64=args[3].to_str().ok_or("invalid duration")?.parse()?;
    if !(1..=10).contains(&seconds){return Err("invalid duration".into())}
    let image=overlay::image(Path::new(&args[0]))?;
    let title=overlay::text(args[2].to_str().ok_or("invalid text")?,1200,96,36.0,true,0xffffff,None)?;
    let (iw,ih)=image.dimensions();
    let (w,h)=(1280usize,720usize);
    let scale=(w as f64/f64::from(iw)).min(600.0/f64::from(ih));
    let (sw,sh)=((f64::from(iw)*scale).round().max(1.0) as usize,(f64::from(ih)*scale).round().max(1.0) as usize);
    let layers=[
        image.layer(((w-sw)/2) as i32,((600-sh)/2) as i32,sw,sh,255),
        title.layer(40,610,1200,96,255),
    ];
    let mut canvas=Vec::new();
    compose(w,h,[24,20,16],&layers,&mut canvas).map_err(|e|format!("{e:?}"))?;
    let settings=VideoSettings{width:w as u32,height:h as u32,fps:30,bitrate:4_000_000,allow_hardware:false};
    let mut nv12=vec![0;settings.frame_bytes()? as usize];
    bgra_to_nv12(w,h,w*4,&canvas,&mut nv12).map_err(|e|format!("{e:?}"))?;
    let mut writer=Mp4Recorder::create(Path::new(&args[1]),settings)?;
    for _ in 0..seconds*30{writer.write_nv12(&nv12)?;}
    writer.finish()?;
    println!("Local 1280x720 image/text MP4 finalized.");
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
