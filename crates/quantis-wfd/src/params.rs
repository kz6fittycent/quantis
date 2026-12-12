//! Wi-Fi Display capability parameters: parse what the sink supports and
//! choose what we send.

/// A video mode from the CEA table that Quantis can send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Bit in the CEA support bitmap.
    cea_bit: u32,
    /// Lowest H.264 level bit (0x01 = 3.1 ... 0x10 = 4.2) that carries it.
    min_level: u8,
}

/// Modes we try, best first. 640x480p60 is mandatory for every sink.
pub const MODES: &[VideoMode] = &[
    VideoMode {
        width: 1920,
        height: 1080,
        fps: 30,
        cea_bit: 7,
        min_level: 0x04,
    },
    VideoMode {
        width: 1280,
        height: 720,
        fps: 30,
        cea_bit: 5,
        min_level: 0x01,
    },
    VideoMode {
        width: 640,
        height: 480,
        fps: 60,
        cea_bit: 0,
        min_level: 0x01,
    },
];

/// H.264 profile bit for Constrained Baseline.
const PROFILE_CBP: u8 = 0x01;

/// One H.264 capability entry from `wfd_video_formats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H264Caps {
    pub profile: u8,
    pub level: u8,
    pub cea: u32,
    pub vesa: u32,
    pub hh: u32,
}

/// Parses the value of `wfd_video_formats`:
/// `native preferred-mode profile level CEA VESA HH latency min-slice
/// slice-enc frame-rate-control max-h max-v[, profile level ...]`.
pub fn parse_video_formats(value: &str) -> Vec<H264Caps> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    let mut fields = value.split_whitespace();
    // native, preferred-display-mode
    if fields.next().is_none() || fields.next().is_none() {
        return Vec::new();
    }
    let rest: String = fields.collect::<Vec<_>>().join(" ");
    rest.split(',')
        .filter_map(|entry| {
            let f: Vec<&str> = entry.split_whitespace().collect();
            let hex8 = |i: usize| f.get(i).and_then(|s| u8::from_str_radix(s, 16).ok());
            let hex32 = |i: usize| f.get(i).and_then(|s| u32::from_str_radix(s, 16).ok());
            Some(H264Caps {
                profile: hex8(0)?,
                level: hex8(1)?,
                cea: hex32(2)?,
                vesa: hex32(3).unwrap_or(0),
                hh: hex32(4).unwrap_or(0),
            })
        })
        .collect()
}

/// What we will send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoChoice {
    pub mode: VideoMode,
    /// Level bit to announce (the sink's own, which covers the mode).
    pub level: u8,
}

impl VideoChoice {
    /// The `wfd_video_formats` value for the M4 SET_PARAMETER.
    pub fn descriptor(&self) -> String {
        format!(
            "00 00 {PROFILE_CBP:02X} {:02X} {:08X} 00000000 00000000 00 0000 0000 00 none none",
            self.level,
            1u32 << self.mode.cea_bit
        )
    }
}

/// Picks the best mode the sink takes in Constrained Baseline, up to
/// `max_height`.
pub fn choose_video(caps: &[H264Caps], max_height: u32) -> Option<VideoChoice> {
    for mode in MODES.iter().filter(|m| m.height <= max_height) {
        for c in caps.iter().filter(|c| c.profile & PROFILE_CBP != 0) {
            if c.cea & (1 << mode.cea_bit) != 0 && c.level >= mode.min_level {
                return Some(VideoChoice {
                    mode: *mode,
                    level: c.level,
                });
            }
        }
    }
    // Every sink must take 640x480p60; fall back to it even if the sink's
    // reply was odd.
    let vga = MODES[MODES.len() - 1];
    Some(VideoChoice {
        mode: vga,
        level: caps.first().map_or(0x01, |c| c.level.max(0x01)),
    })
}

/// Audio formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audio {
    /// AAC, 48 kHz, stereo.
    Aac,
}

impl Audio {
    /// The `wfd_audio_codecs` value for M4.
    pub fn descriptor(&self) -> &'static str {
        match self {
            Audio::Aac => "AAC 00000001 00",
        }
    }
}

/// Picks AAC 48 kHz stereo if the sink lists it. `wfd_audio_codecs` looks
/// like `LPCM 00000003 00, AAC 00000001 00`.
pub fn choose_audio(value: &str) -> Option<Audio> {
    value.split(',').find_map(|entry| {
        let mut f = entry.split_whitespace();
        let (codec, modes) = (f.next()?, f.next()?);
        let modes = u32::from_str_radix(modes, 16).ok()?;
        (codec.eq_ignore_ascii_case("AAC") && modes & 1 != 0).then_some(Audio::Aac)
    })
}

/// The sink's RTP port from `wfd_client_rtp_ports`, e.g.
/// `RTP/AVP/UDP;unicast 19000 0 mode=play`.
pub fn parse_rtp_port(value: &str) -> Option<u16> {
    value
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
        .filter(|p| *p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiple_codec_entries() {
        let caps = parse_video_formats(
            "40 00 02 10 0001FFFF 3FFFFFFF 00000FFF 00 0000 0000 11 none none, 01 10 0001FFFF 3FFFFFFF 00000FFF 00 0000 0000 11 none none",
        );
        assert_eq!(caps.len(), 2);
        assert_eq!(caps[0].profile, 0x02);
        assert_eq!(caps[1].profile, 0x01);
        assert_eq!(caps[1].cea, 0x1FFFF);
    }

    #[test]
    fn chooses_1080p30_cbp_when_offered() {
        let caps =
            parse_video_formats("00 00 03 10 0001FFFF 00000000 00000000 00 0000 0000 00 none none");
        let c = choose_video(&caps, 1080).unwrap();
        assert_eq!((c.mode.width, c.mode.height, c.mode.fps), (1920, 1080, 30));
        assert_eq!(c.level, 0x10);
        assert_eq!(
            c.descriptor(),
            "00 00 01 10 00000080 00000000 00000000 00 0000 0000 00 none none"
        );
    }

    #[test]
    fn skips_modes_the_level_cannot_carry() {
        // Level 3.1 only: 1080p30 needs level 4.
        let caps =
            parse_video_formats("00 00 01 01 000000FF 00000000 00000000 00 0000 0000 00 none none");
        let c = choose_video(&caps, 1080).unwrap();
        assert_eq!(c.mode.height, 720);
    }

    #[test]
    fn ignores_high_profile_only_entries() {
        let caps =
            parse_video_formats("00 00 02 10 000000FF 00000000 00000000 00 0000 0000 00 none none");
        assert_eq!(choose_video(&caps, 1080).unwrap().mode.height, 480);
    }

    #[test]
    fn respects_max_height() {
        let caps =
            parse_video_formats("00 00 01 10 000000FF 00000000 00000000 00 0000 0000 00 none none");
        assert_eq!(choose_video(&caps, 720).unwrap().mode.height, 720);
    }

    #[test]
    fn chooses_aac_when_listed() {
        assert_eq!(
            choose_audio("LPCM 00000003 00, AAC 00000001 00"),
            Some(Audio::Aac)
        );
        assert_eq!(choose_audio("LPCM 00000003 00"), None);
        assert_eq!(choose_audio("none"), None);
    }

    #[test]
    fn parses_rtp_ports() {
        assert_eq!(
            parse_rtp_port("RTP/AVP/UDP;unicast 19000 0 mode=play"),
            Some(19000)
        );
        assert_eq!(parse_rtp_port("RTP/AVP/UDP;unicast 0 0 mode=play"), None);
    }
}
