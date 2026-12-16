// SPDX-License-Identifier: GPL-3.0-only
#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use aethercast_windows_platform::graphics::{DesktopCapture, displays};
    let outputs = displays()?;
    for (i, output) in outputs.iter().enumerate() {
        println!("{i}: {output:?}");
    }

    // Listing is safe for unattended CI; capture requires an explicit choice.
    let mut args = std::env::args().skip(1);
    let Some(arg) = args.next() else {
        println!("Pass a listed index to capture monitor metadata for up to 10 seconds.");
        return Ok(());
    };
    let index: usize = arg.parse()?;
    if args.next().is_some() {
        return Err("expected exactly one display index".into());
    }
    let output = outputs.get(index).ok_or("invalid display index")?;
    let mut capture = DesktopCapture::open(output)?;
    let start = std::time::Instant::now();
    let mut count = 0u64;
    let mut masked = 0u64;
    while start.elapsed() < std::time::Duration::from_secs(10) {
        if let Some(frame) = capture.next_frame(100)? {
            count += 1;
            masked += u64::from(frame.protected_content_masked);
            if count == 1 {
                println!("First frame: {:?}, QPC: {}", frame.texture.dimensions(), frame.present_qpc);
            }
        }
    }
    println!("Captured {count} desktop updates; no image data saved or transmitted.");
    if masked != 0 {
        println!("DXGI masked protected content in {masked} of these updates.");
    }
    if count == 0 {
        return Err("no desktop updates received".into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This diagnostic requires Windows.");
    std::process::exit(1);
}
