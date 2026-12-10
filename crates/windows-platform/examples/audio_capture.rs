// SPDX-License-Identifier: GPL-3.0-only
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use aethercast_windows_platform::audio::{AudioCapture, endpoints};
    let devices = endpoints()?;
    for (i, device) in devices.iter().enumerate() {
        println!("{i}: {:?} endpoint", device.kind);
    }
    let mut args = std::env::args().skip(1);
    let Some(arg) = args.next() else {
        println!("Pass an endpoint index to capture packet metadata for 5 seconds.");
        return Ok(());
    };
    let index: usize = arg.parse()?;
    if args.next().is_some() { return Err("expected exactly one endpoint index".into()); }
    let endpoint = devices.get(index).ok_or("invalid endpoint index")?;
    let mut capture = AudioCapture::open(endpoint)?;
    let format = capture.format();
    println!("{} Hz, {} channels, {} bits, tag {}", format.sample_rate, format.channels, format.bits_per_sample, format.format_tag);
    let start = std::time::Instant::now();
    let mut frames = 0u64;
    let mut packets = 0u64;
    let mut discontinuities = 0u64;
    while start.elapsed() < std::time::Duration::from_secs(5) {
        for _ in 0..64 {
            let Some(packet) = capture.next_packet()? else { break };
            frames += u64::from(packet.frames);
            packets += 1;
            discontinuities += u64::from(packet.discontinuity);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    println!("{packets} packets, {frames} frames, {discontinuities} discontinuities; no audio saved or transmitted.");
    if packets == 0 { return Err("no audio packets received; play audio for loopback".into()); }
    Ok(())
}
#[cfg(not(windows))]
fn main() {
    eprintln!("This diagnostic requires Windows.");
    std::process::exit(1);
}
