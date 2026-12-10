// SPDX-License-Identifier: GPL-3.0-only
//! Explicit loopback-only, synthetic audiovisual publishing diagnostic. No screen or
//! microphone is accessed. Start a local RTMP server separately.
#[cfg(windows)]
fn main() -> Result<(),Box<dyn std::error::Error>> {
    use aethercast_windows_platform::{recording::{AudioSettings,VideoSettings},stream::VideoPublisher};
    use aethercast_portable_core::{audio_mix::{mix_stereo,Track},audio_resample::Upsampler,pixel_conversion::bgra_to_nv12,scene_compose::{compose,Layer}};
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
    let audio=AudioSettings{sample_rate:48_000,channels:2,bytes_per_second:16_000};
    let mut publisher=VideoPublisher::connect_with_audio(&format!("rtmp://127.0.0.1:{port}/live"),"aethercast-test",settings,Some(audio))?;
    let mut pcm=Vec::with_capacity(1600*4);
    let mut frame=vec![128;settings.frame_bytes()? as usize];
    let mut source=vec![0u8;320*240*4];
    let mut canvas=Vec::new();
    let mut mono_a=Vec::with_capacity(1470);
    let mut mono_b=Vec::with_capacity(1470);
    let mut mixed=Vec::new();
    let mut stereo=Vec::with_capacity(1470);
    let mut resampled=Vec::with_capacity(1600);
    let mut upsampler=Upsampler::new(44_100,48_000).map_err(|e|format!("{e:?}"))?;
    let label=aethercast_windows_platform::overlay::text("AetherCast · Test",280,32,20.0,true,0xffffff,Some(0x202030))?;
    let start=Instant::now();
    for index in 0..u64::from(seconds)*30 {
        let tick=start+Duration::from_nanos(index*1_000_000_000/30);
        if let Some(wait)=tick.checked_duration_since(Instant::now()){std::thread::sleep(wait);}
        for (y,row) in source.chunks_exact_mut(320*4).enumerate(){
            for (x,pixel) in row.chunks_exact_mut(4).enumerate(){
                let v=(((x/16+y/16+index as usize/3)%12)*21) as u8;
                pixel.copy_from_slice(&[v,v,v,255]);
            }
        }
        let marker=[0,120,255,220];
        let layers=[
            Layer{bgra:&source,width:320,height:240,stride:1280,x:0,y:0,target_width:320,target_height:240,opacity:255},
            Layer{bgra:&marker,width:1,height:1,stride:4,x:(index%280) as i32,y:100,target_width:40,target_height:40,opacity:200},
            label.layer(20,10,280,32,255),
        ];
        compose(320,240,[0,0,0],&layers,&mut canvas).map_err(|e|format!("{e:?}"))?;
        bgra_to_nv12(320,240,1280,&canvas,&mut frame).map_err(|e|format!("{e:?}"))?;
        publisher.publish_nv12(&frame)?;
        mono_a.clear();mono_b.clear();
        for sample in 0..1470u64{
            let t=(index*1470+sample) as f64/44_100.0;
            mono_a.push(( (t*440.0*std::f64::consts::TAU).sin()*2048.0) as i16);
            mono_b.push(( (t*660.0*std::f64::consts::TAU).sin()*1024.0) as i16);
        }
        mix_stereo(&[
            Track{pcm:&mono_a,channels:1,gain_permille:1000},
            Track{pcm:&mono_b,channels:1,gain_permille:500},
        ],1470,&mut mixed).map_err(|e|format!("{e:?}"))?;
        stereo.clear();
        stereo.extend(mixed.chunks_exact(2).map(|s|[s[0],s[1]]));
        resampled.clear();
        upsampler.push(&stereo,&mut resampled).map_err(|e|format!("{e:?}"))?;
        pcm.clear();
        for sample in resampled.iter().flatten(){pcm.extend_from_slice(&sample.to_le_bytes());}
        publisher.publish_pcm16(&pcm)?;
        if Instant::now().saturating_duration_since(tick)>Duration::from_secs(2){
            return Err("encoder or connection fell behind".into());
        }
    }
    resampled.clear();
    upsampler.finish(&mut resampled).map_err(|e|format!("{e:?}"))?;
    pcm.clear();
    for sample in resampled.iter().flatten(){pcm.extend_from_slice(&sample.to_le_bytes());}
    publisher.publish_pcm16(&pcm)?;
    publisher.finish()?;
    println!("Synthetic H264/AAC published to local RTMP server; verify playback separately.");
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
