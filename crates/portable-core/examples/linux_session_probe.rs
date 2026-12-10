// SPDX-License-Identifier: GPL-3.0-only
//! Local, non-capturing session probe for Linux development and support.
#[cfg(any(target_os = "linux", test))]
mod probe {
    #[derive(Debug, PartialEq, Eq)]
    pub enum Session {
        Wayland,
        X11,
        Ambiguous,
        Headless,
    }

    pub fn session(declared: &str, wayland: bool, x11: bool) -> Session {
        match declared.trim() {
            "wayland" => Session::Wayland,
            "x11" => Session::X11,
            // An explicit non-graphical session must not inherit capture routing.
            "tty" | "console" => Session::Headless,
            _ => match (wayland, x11) {
                (true, false) => Session::Wayland,
                (false, true) => Session::X11,
                (true, true) => Session::Ambiguous,
                (false, false) => Session::Headless,
            },
        }
    }

    impl Session {
        pub fn guidance(&self) -> &'static str {
            match self {
                Self::Wayland => "wayland: use the ScreenCast portal and request user consent",
                Self::X11 => "x11: verify display access before offering an X11 capture backend",
                Self::Ambiguous => "ambiguous: check the session; do not fall back to X11",
                Self::Headless => "headless: no graphical capture route inferred",
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn wayland_sessions_do_not_route_to_xwayland() {
            assert_eq!(session("wayland", true, true), Session::Wayland);
            assert_eq!(session("wayland", false, true), Session::Wayland);
        }

        #[test]
        fn unspecified_sessions_are_classified_without_guessing() {
            assert_eq!(session("", true, true), Session::Ambiguous);
            assert_eq!(session("", false, false), Session::Headless);
            assert_eq!(session("", false, true), Session::X11);
            assert_eq!(session("", true, false), Session::Wayland);
        }

        #[test]
        fn explicit_session_takes_precedence_over_inherited_variables() {
            assert_eq!(session("tty", true, true), Session::Headless);
            assert_eq!(session("x11", true, true), Session::X11);
            assert!(Session::Wayland.guidance().contains("consent"));
        }
    }
}

#[cfg(target_os = "linux")]
fn main() {
    fn nonempty(name: &str) -> bool {
        std::env::var_os(name).is_some_and(|value| !value.is_empty())
    }

    let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let route = probe::session(
        &session_type,
        nonempty("WAYLAND_DISPLAY"),
        nonempty("DISPLAY"),
    );
    println!("{}", route.guidance());
    println!("Capture support: not tested (no display or portal connection opened).");
}

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("Linux session diagnostics are not available on this platform.");
}
