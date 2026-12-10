// SPDX-License-Identifier: GPL-3.0-only
//! Read-only diagnostics. No capture, encoder activation, or transmission.
#[cfg(windows)]
fn main()->Result<(),Box<dyn std::error::Error>>{
    use aethercast_windows_platform::{codec_probe::{hardware_encoders,Codec},windows_list::windows};
    for codec in [Codec::H264,Codec::Hevc,Codec::Av1]{
        let candidates=hardware_encoders(codec)?;
        println!("{codec:?}: {} registered hardware candidates",candidates.len());
        for candidate in candidates{println!("  {:?} {:?}",candidate.name,candidate.clsid);}
    }
    let args:Vec<_>=std::env::args().skip(1).collect();
    if args.is_empty(){return Ok(())}
    if args!=["--windows"]{return Err("only --windows is supported".into())}
    // Deliberate opt-in; print local titles only to the user's terminal.
    for (i,window) in windows()?.iter().enumerate(){
        println!("{i}: pid={} {:?} {}",window.process_id,window.bounds,window.title.escape_debug());
    }
    Ok(())
}
#[cfg(not(windows))]
fn main(){eprintln!("Windows required");std::process::exit(1);}
