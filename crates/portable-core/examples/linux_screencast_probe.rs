// SPDX-License-Identifier: GPL-3.0-only
//! Inspect an already-running ScreenCast portal without starting a session.
#[cfg(any(target_os = "linux", test))]
mod model {
    pub fn unique_owner(line: &[u8]) -> Option<&str> {
        let text = std::str::from_utf8(line).ok()?.trim_ascii();
        let quoted = text.strip_prefix("s \"")?.strip_suffix('"')?;
        let name = quoted.strip_prefix(':')?;
        (quoted.len() <= 255
            && name.contains('.')
            && name.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            }))
        .then_some(quoted)
    }

    pub fn uint_property(line: &[u8]) -> Option<u32> {
        let mut fields = std::str::from_utf8(line).ok()?.split_ascii_whitespace();
        if fields.next()? != "v" || fields.next()? != "u" {
            return None;
        }
        let bits = fields.next()?;
        if fields.next().is_some() || !bits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        bits.parse().ok()
    }

    #[derive(Debug, PartialEq, Eq)]
    pub struct Sources {
        pub monitor: bool,
        pub window: bool,
        pub virtual_monitor: bool,
        pub unknown_bits: u32,
    }

    impl From<u32> for Sources {
        fn from(bits: u32) -> Self {
            Self {
                monitor: bits & 1 != 0,
                window: bits & 2 != 0,
                virtual_monitor: bits & 4 != 0,
                unknown_bits: bits & !7,
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_accepts_a_bus_assigned_unique_name() {
            assert_eq!(unique_owner(b"s \":1.42\"\n"), Some(":1.42"));
            for bad in [
                b"s \"org.freedesktop.portal.Desktop\"".as_slice(),
                b"s \":1.42\" extra",
                b"s \":1\\.42\"",
                b"s \":1..42\"",
                b"s \":148\"",
                b"v s \":1.42\"",
            ] {
                assert_eq!(unique_owner(bad), None, "{bad:?}");
            }
        }

        #[test]
        fn distinguishes_zero_and_known_bits() {
            let zero = Sources::from(uint_property(b"v u 0\n").unwrap());
            assert_eq!(
                (zero.monitor, zero.window, zero.virtual_monitor),
                (false, false, false)
            );
            let some = Sources::from(uint_property(b"v u 5\n").unwrap());
            assert_eq!(
                (some.monitor, some.window, some.virtual_monitor),
                (true, false, true)
            );
        }

        #[test]
        fn preserves_unknown_flags_without_guessing_capabilities() {
            let s = Sources::from(uint_property(b"v u 10").unwrap());
            assert_eq!(
                s,
                Sources {
                    monitor: false,
                    window: true,
                    virtual_monitor: false,
                    unknown_bits: 8
                }
            );
        }

        #[test]
        fn rejects_wrong_types_and_malformed_responses() {
            for bad in [
                b"v i 1".as_slice(),
                b"u 1",
                b"v u 1 extra",
                b"v u -1",
                b"v u +1",
                b"v u 4294967296",
                b"u",
                b"",
            ] {
                assert_eq!(uint_property(bad), None);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn bus_call(args: &[&str]) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};
    let output = Command::new("busctl")
        .args([
            "--user",
            "--auto-start=no",
            "--timeout=2s",
            "--no-pager",
            "--allow-interactive-authorization=no",
            "call",
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

#[cfg(target_os = "linux")]
fn portal_owner() -> Option<String> {
    let output = bus_call(&[
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetNameOwner",
        "s",
        "org.freedesktop.portal.Desktop",
    ])?;
    model::unique_owner(&output).map(str::to_owned)
}

#[cfg(target_os = "linux")]
fn read_property(owner: &str, name: &str) -> Option<u32> {
    let output = bus_call(&[
        owner,
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.DBus.Properties",
        "Get",
        "ss",
        "org.freedesktop.portal.ScreenCast",
        name,
    ])?;
    model::uint_property(&output)
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    use aethercast_portable_core::screencast::{CursorMode, validate_selection};
    use std::process::ExitCode;

    let Some(owner) = portal_owner() else {
        eprintln!("ScreenCast not verified: no identifiable running portal.");
        return ExitCode::FAILURE;
    };
    let Some(version) = read_property(&owner, "version").filter(|&v| v > 0) else {
        eprintln!("ScreenCast not verified: interface version unavailable or invalid.");
        return ExitCode::FAILURE;
    };
    let Some(source_bits) = read_property(&owner, "AvailableSourceTypes") else {
        eprintln!("ScreenCast not verified: advertised source types unavailable or invalid.");
        return ExitCode::FAILURE;
    };
    let cursor_bits = if version >= 2 {
        let Some(bits) = read_property(&owner, "AvailableCursorModes") else {
            eprintln!("ScreenCast not verified: advertised cursor modes unavailable or invalid.");
            return ExitCode::FAILURE;
        };
        Some(bits)
    } else {
        None
    };
    if portal_owner().as_deref() != Some(owner.as_str()) {
        eprintln!("ScreenCast not verified: portal owner changed during inspection.");
        return ExitCode::FAILURE;
    }
    let sources = model::Sources::from(source_bits);
    println!("ScreenCast interface version: {version}.");
    println!(
        "Advertised sources: monitor={}, window={}, virtual={}, unknown_bits={:#x}.",
        sources.monitor, sources.window, sources.virtual_monitor, sources.unknown_bits
    );
    if let Some(bits) = cursor_bits {
        println!(
            "Advertised cursor modes: hidden={}, embedded={}, metadata={}, unknown_bits={:#x}.",
            bits & 1 != 0,
            bits & 2 != 0,
            bits & 4 != 0,
            bits & !7
        );
    } else {
        println!("Legacy interface: default hidden cursor, no explicit cursor modes.");
    }
    let verified = validate_selection(
        version,
        Some(source_bits),
        cursor_bits,
        1,
        false,
        CursorMode::Hidden,
    )
    .is_ok();
    println!("Monitor with hidden cursor advertised as selectable: {verified}.");
    println!("Consent, PipeWire availability, and capture were not tested.");
    ExitCode::SUCCESS
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("ScreenCast portal diagnostics are Linux-only.");
    std::process::ExitCode::FAILURE
}
