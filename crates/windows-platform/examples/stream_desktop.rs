// SPDX-License-Identifier: GPL-3.0-only
//! Explicit opt-in SDR monitor/audio -> local RTMP diagnostic.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use aethercast_windows_platform::{
        audio::{AudioCapture, Pcm16Converter, endpoints},
        clock::QpcClock,
        graphics::{DesktopCapture, displays},
        recording::{AudioSettings, VideoSettings},
        stream::VideoPublisher,
    };
    use std::time::{Duration, Instant};
    let mut args = std::env::args_os().skip(1);
    let outputs = displays()?;
    let Some(index) = args.next() else {
        for (i, output) in outputs.iter().enumerate() { println!("{i}: {output:?}"); }
        for (i, endpoint) in endpoints()?.iter().enumerate() { println!("Audio {i}: {:?}", endpoint.kind); }
        println!("Usage: stream_desktop <monitor-index> <seconds:1-60> <local-port> [audio-index]");
        return Ok(());
    };
    let index: usize = index.to_str().ok_or("invalid monitor index")?.parse()?;
    let seconds: u32 = args.next().ok_or("duration required")?.to_str().ok_or("invalid duration")?.parse()?;
    let port:u16=args.next().ok_or("local port required")?.to_str().ok_or("invalid port")?.parse()?;
    if port==0{return Err("invalid port".into())}
    let audio_index = args.next().map(|s| -> Result<usize,Box<dyn std::error::Error>> {
        Ok(s.to_str().ok_or("invalid audio index")?.parse()?)
    }).transpose()?;
    if args.next().is_some() || !(1..=60).contains(&seconds) { return Err("invalid arguments".into()); }
    let monitor = outputs.get(index).ok_or("invalid monitor index")?;
    if monitor.rotation != 1 { return Err("only non-rotated SDR monitors supported".into()); }
    let mut capture = DesktopCapture::open(monitor)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if capture.next_frame(100)?.is_some() { break; }
        if Instant::now() >= deadline { return Err("no initial desktop frame".into()); }
    }
    let mut frame = Vec::new();
    let (width,height) = capture.read_latest_nv12(&mut frame)?;
    let settings = VideoSettings { width,height,fps:30,bitrate:6_000_000,allow_hardware:false };
    let mut audio = if let Some(index) = audio_index {
        let devices = endpoints()?;
        let capture = AudioCapture::open(devices.get(index).ok_or("invalid audio index")?)?;
        let format = capture.format();
        if format.channels!=2 || ![44_100,48_000].contains(&format.sample_rate){return Err("RTMP diagnostic requires stereo 44.1 or 48 kHz".into())}
        let converter = Pcm16Converter::new(format)?;
        let config = AudioSettings {
            sample_rate:format.sample_rate,channels:u32::from(format.channels),bytes_per_second:16_000,
        };
        Some((capture,converter,config))
    } else { None };
    let mut writer=VideoPublisher::connect_with_audio(
        &format!("rtmp://127.0.0.1:{port}/live"),"aethercast-desktop",settings,audio.as_ref().map(|a|a.2)
    )?;
    let clock = QpcClock::new()?;
    let origin = clock.now_100ns()?;
    let start = Instant::now();
    let mut audio_data = Vec::new();
    let mut lost_timestamps = 0u64;
    let mut discontinuities = 0u64;
    let mut silence_frames = 0u64;
    let mut silence = Vec::new();
    // Fill explicit timeline gaps, including no loopback packets during silence.
    let mut pad_audio = |writer: &mut VideoPublisher, end: u64, align: usize| -> Result<(),Box<dyn std::error::Error>> {
        while writer.audio_input_frames() < end {
            let n = (end-writer.audio_input_frames()).min(4096);
            silence.resize(n as usize*align,0);
            writer.publish_pcm16(&silence)?;
            silence_frames += n;
        }
        Ok(())
    };
    let mut updates = 1u64;
    let mut repeats = 0u64;
    let count = u64::from(seconds) * u64::from(settings.fps);
    for index in 0..count {
        let tick = start + Duration::from_nanos(index * 1_000_000_000 / u64::from(settings.fps));
        if let Some(wait) = tick.checked_duration_since(Instant::now()) { std::thread::sleep(wait); }
        if index > 0 {
            if capture.next_frame(0)?.is_some() {
                if capture.read_latest_nv12(&mut frame)? != (width,height) {
                    return Err("monitor size changed; stop and retry recording".into());
                }
                updates += 1;
            } else { repeats += 1; }
        }
        writer.publish_nv12(&frame)?;
        if let Some((capture,converter,config)) = audio.as_mut() {
            let align = config.channels as usize*2;
            let limit = u64::from(seconds)*u64::from(config.sample_rate);
            for _ in 0..64 {
                let Some(packet) = capture.next_packet()? else { break };
                discontinuities += u64::from(packet.discontinuity);
                let Some(qpc) = packet.qpc_100ns else { lost_timestamps += 1; continue };
                // Signed arithmetic trims samples captured before the video origin.
                let delta = i128::from(qpc)-i128::from(origin);
                let position = (delta*i128::from(config.sample_rate)).div_euclid(10_000_000);
                let end = (position+i128::from(packet.frames)).clamp(0,i128::from(limit)) as u64;
                let begin = position.max(i128::from(writer.audio_input_frames())).clamp(0,i128::from(limit)) as u64;
                if end <= begin { continue; }
                converter.convert(&packet,&mut audio_data)?;
                pad_audio(&mut writer,begin,align)?;
                let offset = usize::try_from(i128::from(begin)-position)?*align;
                let length = (end-begin) as usize*align;
                writer.publish_pcm16(audio_data.get(offset..offset+length).ok_or("audio packet layout mismatch")?)?;
            }
            // Bound lag while leaving 200 ms for delayed packets.
            let elapsed_frames = (index+1)*u64::from(config.sample_rate)/u64::from(settings.fps);
            let lag_limit = elapsed_frames.saturating_sub(u64::from(config.sample_rate)/5).min(limit);
            pad_audio(&mut writer,lag_limit,align)?;
        }
        // Abort rather than creating an unbounded catch-up queue if encoding
        // cannot keep up. The fallback does not promise real-time 30 fps.
        if Instant::now().saturating_duration_since(tick) > Duration::from_secs(2) {
            writer.finish()?;
            return Err("encoder or local connection fell behind; publishing stopped".into());
        }
    }
    if let Some((_,_,config)) = audio.as_ref() {
        pad_audio(&mut writer,u64::from(seconds)*u64::from(config.sample_rate),config.channels as usize*2)?;
        println!("Audio: {} frames, {discontinuities} discontinuities, {lost_timestamps} missing timestamps, {silence_frames} gap-fill frames",writer.audio_input_frames());
    }
    writer.finish()?;
    println!("Submitted {count} frames ({updates} desktop updates, {repeats} repeats) to local RTMP; verify playback separately.");
    Ok(())
}
#[cfg(not(windows))]
fn main() { eprintln!("Windows required"); std::process::exit(1); }
