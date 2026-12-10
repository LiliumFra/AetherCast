// SPDX-License-Identifier: GPL-3.0-only
//! Explicit multi-endpoint desktop streaming to a local RTMP server only.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_windows_platform::{audio::endpoints,graphics::{displays,DesktopCapture},live_mix::LiveMixer,reconnect::{ConnectionState,ReconnectingPublisher,RetryPolicy},recording::{AudioSettings,VideoSettings}};
    use std::time::{Duration,Instant};
    let args:Vec<_>=std::env::args().skip(1).collect();
    let monitors=displays()?;let endpoints=endpoints()?;
    if args.is_empty(){
        for (i,d) in monitors.iter().enumerate(){println!("Monitor {i}: {}",d.name)}
        for (i,d) in endpoints.iter().enumerate(){println!("Audio {i}: {:?}",d.kind)}
        println!("Usage: stream_desktop_multi <monitor-index> <seconds:1-60> <local-port> <audio-index:gain>...");
        return Ok(())
    }
    if !(4..=11).contains(&args.len()){return Err("invalid arguments".into())}
    let index:usize=args[0].parse()?;let seconds:u32=args[1].parse()?;let port:u16=args[2].parse()?;
    if !(1..=60).contains(&seconds)||port==0{return Err("invalid duration or port".into())}
    let mut selected=Vec::new();
    for arg in &args[3..]{
        let (i,g)=arg.split_once(':').ok_or("audio selection must be index:gain")?;
        let endpoint=endpoints.get(i.parse::<usize>()?).ok_or("invalid endpoint")?;
        selected.push((endpoint.clone(),g.parse::<u16>()?));
    }
    let display=monitors.get(index).ok_or("invalid monitor")?;
    if display.rotation!=1{return Err("nonrotated SDR monitor required".into())}
    let mut capture=DesktopCapture::open(display)?;
    let deadline=Instant::now()+Duration::from_secs(5);
    loop{if capture.next_frame(100)?.is_some(){break}if Instant::now()>=deadline{return Err("no desktop frames".into())}}
    let mut frame=Vec::new();
    let (width,height)=capture.read_latest_nv12(&mut frame)?;
    let video=VideoSettings{width,height,fps:30,bitrate:6_000_000,allow_hardware:false};
    let audio=AudioSettings{sample_rate:48_000,channels:2,bytes_per_second:16_000};
    let mut mixer=LiveMixer::open(&selected,100)?;
    let mut publisher=ReconnectingPublisher::new(&format!("rtmp://127.0.0.1:{port}/live"),"aethercast-multi",video,Some(audio),RetryPolicy::default())?;
    let end=Instant::now()+Duration::from_secs(u64::from(seconds));
    let mut next_tick=Instant::now();
    let mut submitted=0u64;
    let mut sessions=0u64;
    let mut pcm=Vec::new();
    while Instant::now()<end{
        match publisher.poll()?{
            ConnectionState::Waiting=>{std::thread::sleep(Duration::from_millis(20));continue}
            ConnectionState::Exhausted=>return Err("RTMP retries exhausted".into()),
            ConnectionState::NewSession=>{
                sessions+=1;mixer.restart_timeline()?;next_tick=Instant::now();
                println!("Connected session {sessions}; new media epoch");
            }
            ConnectionState::Ready=>{}
        }
        if let Some(wait)=next_tick.checked_duration_since(Instant::now()){std::thread::sleep(wait)}
        if capture.next_frame(0)?.is_some()&&capture.read_latest_nv12(&mut frame)?!=(width,height){
            return Err("monitor size changed".into())
        }
        mixer.poll(u64::MAX,&mut pcm)?;
        match publisher.publish(&frame,Some(&pcm))?{
            ConnectionState::Ready=>submitted+=1,
            ConnectionState::Exhausted=>return Err("RTMP retries exhausted".into()),
            _=>{}
        }
        next_tick+=Duration::from_nanos(1_000_000_000/30);
        if Instant::now().saturating_duration_since(next_tick)>Duration::from_secs(2){return Err("local pipeline fell behind".into())}
    }
    publisher.finish()?;
    if submitted==0{return Err("no video submitted".into())}
    println!("Submitted {submitted} video frames in {sessions} sessions; mixer stats: {:?}",mixer.stats());
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
