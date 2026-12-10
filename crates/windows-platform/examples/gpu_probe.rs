// SPDX-License-Identifier: GPL-3.0-only
#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    let adapters = aethercast_windows_platform::probe_adapters()?;
    println!("AetherCast DXGI diagnostic — {} adapter(s)", adapters.len());
    for adapter in adapters {
        println!("{:?}", adapter);
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This diagnostic requires Windows.");
    std::process::exit(1);
}
