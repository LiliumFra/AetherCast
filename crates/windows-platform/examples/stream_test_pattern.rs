// SPDX-License-Identifier: GPL-3.0-only
//! Explicit loopback-only, synthetic video publishing diagnostic. No screen or
//! microphone is accessed. Start a local RTMP server separately.
#[cfg(windows)]
fn main() -> Result<(),Box<dyn std::error::Error>> {
    use aethercast_windows_platform::{recording::VideoSettings,stream::VideoPublisher};
    use std::time::{Duration,Instant};
    let mut args=std::env::args().skip(1);
    let Some(seconds)=args.next() else {
        println!("Usage: stream_test_pattern <seconds:1-60> [local-port]");
        return Ok(());
    };
    let seconds:u32=seconds.parse()?;
    let port:u16=args.next().map(|s|s.parse()).transpose()?.unwrap_or(1935);
    if !(1..=60).contains(&seconds)||port==0||args.next().is_some(){return Err("invalid arguments".into())}
    let settings=VideoSettings{width:320,height:240,fps:30,bitrate:500_000,allow_hardware:false};
    let mut publisher=VideoPublisher::connect(&format!("rtmp://127.0.0.1:{port}/live"),"aethercast-test",settings)?;
    let mut frame=vec![128;settings.frame_bytes()? as usize];
    let start=Instant::now();
    for index in 0..u64::from(seconds)*30 {
        let tick=start+Duration::from_nanos(index*1_000_000_000/30);
        if let Some(wait)=tick.checked_duration_since(Instant::now()){std::thread::sleep(wait);}
        for (y,row) in frame[..320*240].chunks_exact_mut(320).enumerate(){
            for (x,pixel) in row.iter_mut().enumerate(){
                *pixel=16+(((x/16+y/16+index as usize/3)%12)*18) as u8;
            }
        }
        publisher.publish_nv12(&frame)?;
        if Instant::now().saturating_duration_since(tick)>Duration::from_secs(2){
            return Err("encoder or connection fell behind".into());
        }
    }
    publisher.finish()?;
    println!("Synthetic video published to local RTMP server; verify playback separately.");
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
