// SPDX-License-Identifier: GPL-3.0-only
//! Opt-in SDR monitor -> NV12 -> H.264 MP4 diagnostic, not a live studio.
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use aethercast_windows_platform::{graphics::{DesktopCapture, displays}, recording::{Mp4Recorder, VideoSettings}};
    use std::{path::PathBuf, time::{Duration, Instant}};
    let mut args = std::env::args_os().skip(1);
    let outputs = displays()?;
    let Some(index) = args.next() else {
        for (i, output) in outputs.iter().enumerate() { println!("{i}: {output:?}"); }
        println!("Usage: record_desktop <monitor-index> <new-file.mp4> <seconds:1-60>");
        return Ok(());
    };
    let index: usize = index.to_str().ok_or("invalid monitor index")?.parse()?;
    let path = PathBuf::from(args.next().ok_or("output path required")?);
    let seconds: u32 = args.next().ok_or("duration required")?.to_str().ok_or("invalid duration")?.parse()?;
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
    let mut writer = Mp4Recorder::create(&path, settings)?;
    let start = Instant::now();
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
        writer.write_nv12(&frame)?;
        // Abort rather than creating an unbounded catch-up queue if encoding
        // cannot keep up. The fallback does not promise real-time 30 fps.
        if Instant::now().saturating_duration_since(tick) > Duration::from_secs(2) {
            writer.finish()?;
            return Err("CPU fallback fell behind; partial recording finalized".into());
        }
    }
    writer.finish()?;
    println!("Recorded {count} frames ({updates} desktop updates, {repeats} repeats) to {}",path.display());
    Ok(())
}
#[cfg(not(windows))]
fn main() { eprintln!("Windows required"); std::process::exit(1); }
