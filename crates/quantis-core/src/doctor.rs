//! Checks that the system has what Quantis needs: GStreamer elements and a
//! Wayland session with the screen-cast portal.

use std::fmt;

/// One capability Quantis needs, met by any one of several GStreamer elements.
#[derive(Debug, Clone, Copy)]
pub struct Requirement {
    /// What the elements are for, shown to the user.
    pub purpose: &'static str,
    /// Element factory names, in order of preference.
    pub candidates: &'static [&'static str],
    /// Debian/Ubuntu package that ships the first fallback, for the hint.
    pub package_hint: &'static str,
    /// Whether Quantis can work at all without it.
    pub required: bool,
}

/// The GStreamer capabilities Quantis uses, in pipeline order.
pub const REQUIREMENTS: &[Requirement] = &[
    Requirement {
        purpose: "screen capture (PipeWire)",
        candidates: &["pipewiresrc"],
        package_hint: "gstreamer1.0-pipewire",
        required: true,
    },
    Requirement {
        purpose: "video conversion",
        candidates: &["videoconvert"],
        package_hint: "gstreamer1.0-plugins-base",
        required: true,
    },
    Requirement {
        purpose: "video scaling",
        candidates: &["videoscale"],
        package_hint: "gstreamer1.0-plugins-base",
        required: true,
    },
    Requirement {
        purpose: "H.264 encoder",
        candidates: &[
            "nvh264enc",
            "vah264enc",
            "vaapih264enc",
            "x264enc",
            "openh264enc",
        ],
        package_hint: "gstreamer1.0-plugins-ugly",
        required: true,
    },
    Requirement {
        purpose: "H.264 parser",
        candidates: &["h264parse"],
        package_hint: "gstreamer1.0-plugins-bad",
        required: true,
    },
    Requirement {
        purpose: "AAC audio encoder",
        candidates: &["fdkaacenc", "avenc_aac", "voaacenc"],
        package_hint: "gstreamer1.0-libav",
        required: false,
    },
    Requirement {
        purpose: "MPEG-TS muxer (Miracast)",
        candidates: &["mpegtsmux"],
        package_hint: "gstreamer1.0-plugins-bad",
        required: true,
    },
    Requirement {
        purpose: "RTP MPEG-TS payloader (Miracast)",
        candidates: &["rtpmp2tpay"],
        package_hint: "gstreamer1.0-plugins-good",
        required: true,
    },
];

/// Outcome of checking one requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub purpose: &'static str,
    /// The first candidate element that exists, if any.
    pub found: Option<&'static str>,
    pub package_hint: &'static str,
    pub required: bool,
}

impl Check {
    /// True when the requirement is met or can be done without.
    pub fn ok(&self) -> bool {
        self.found.is_some() || !self.required
    }
}

impl fmt::Display for Check {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.found, self.required) {
            (Some(el), _) => write!(f, "ok      {}: {el}", self.purpose),
            (None, true) => write!(f, "MISSING {}: install {}", self.purpose, self.package_hint),
            (None, false) => write!(
                f,
                "absent  {} (optional): install {}",
                self.purpose, self.package_hint
            ),
        }
    }
}

/// Checks each requirement with `has_element`, which says whether a
/// GStreamer element factory of that name exists.
pub fn check_with(has_element: impl Fn(&str) -> bool) -> Vec<Check> {
    REQUIREMENTS
        .iter()
        .map(|r| Check {
            purpose: r.purpose,
            found: r.candidates.iter().copied().find(|c| has_element(c)),
            package_hint: r.package_hint,
            required: r.required,
        })
        .collect()
}

/// Checks the requirements against the GStreamer installation on this system.
pub fn check_gstreamer() -> Result<Vec<Check>, crate::Error> {
    gstreamer::init()?;
    Ok(check_with(|name| {
        gstreamer::ElementFactory::find(name).is_some()
    }))
}

/// The desktop session, as far as the environment says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// `XDG_SESSION_TYPE`, e.g. `wayland` or `x11`.
    pub kind: Option<String>,
    /// `XDG_CURRENT_DESKTOP`, e.g. `ubuntu:GNOME` or `KDE`.
    pub desktop: Option<String>,
    /// Whether `WAYLAND_DISPLAY` is set.
    pub wayland_display: bool,
}

impl Session {
    pub fn from_env() -> Self {
        let var = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
        Session {
            kind: var("XDG_SESSION_TYPE"),
            desktop: var("XDG_CURRENT_DESKTOP"),
            wayland_display: var("WAYLAND_DISPLAY").is_some(),
        }
    }

    /// True when this looks like a Wayland session, where capture goes
    /// through the xdg-desktop-portal ScreenCast portal.
    pub fn is_wayland(&self) -> bool {
        self.wayland_display || self.kind.as_deref() == Some("wayland")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_first_available_candidate() {
        let checks = check_with(|n| n == "x264enc" || n == "vah264enc");
        let h264 = checks
            .iter()
            .find(|c| c.purpose == "H.264 encoder")
            .unwrap();
        assert_eq!(h264.found, Some("vah264enc"));
    }

    #[test]
    fn missing_required_is_not_ok_but_missing_optional_is() {
        let checks = check_with(|_| false);
        assert!(checks.iter().filter(|c| c.required).all(|c| !c.ok()));
        assert!(checks.iter().filter(|c| !c.required).all(|c| c.ok()));
    }

    #[test]
    fn display_names_the_package_to_install() {
        let checks = check_with(|_| false);
        let pw = &checks[0];
        assert_eq!(
            pw.to_string(),
            "MISSING screen capture (PipeWire): install gstreamer1.0-pipewire"
        );
    }

    #[test]
    fn wayland_detection() {
        let s = Session {
            kind: Some("x11".into()),
            desktop: None,
            wayland_display: false,
        };
        assert!(!s.is_wayland());
        let s = Session {
            kind: Some("wayland".into()),
            ..s
        };
        assert!(s.is_wayland());
    }
}
