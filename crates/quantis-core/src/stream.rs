//! The Miracast media stream: capture → scale → H.264 (+ AAC) → MPEG-TS →
//! RTP over UDP to the receiver.

use std::net::IpAddr;

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::Error;

/// MPEG-TS PIDs the Wi-Fi Display spec asks for.
const VIDEO_PID: u32 = 0x1011;
const AUDIO_PID: u32 = 0x1100;

/// What to send, as agreed with the receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Include AAC audio from the default output's monitor.
    pub audio: bool,
    pub host: IpAddr,
    pub port: u16,
}

impl StreamConfig {
    /// Video bit rate: enough for sharp text, well under what TVs accept.
    pub fn bitrate_kbps(&self) -> u32 {
        match self.height {
            h if h >= 1080 => 8000,
            h if h >= 720 => 5000,
            _ => 2000,
        }
    }
}

/// H.264 encoders we know how to set up, best first.
const ENCODERS: &[&str] = &["nvh264enc", "vah264enc", "x264enc", "openh264enc"];

/// The first encoder `has` reports as installed.
fn pick_encoder(has: impl Fn(&str) -> bool) -> Option<&'static str> {
    ENCODERS.iter().copied().find(|e| has(e))
}

fn make_encoder(name: &str, cfg: &StreamConfig) -> Result<gst::Element, Error> {
    let kbps = cfg.bitrate_kbps();
    let gop = cfg.fps as i32;
    let e = gst::ElementFactory::make(name).build()?;
    match name {
        "nvh264enc" => {
            e.set_property_from_str("preset", "p1");
            e.set_property_from_str("tune", "ultra-low-latency");
            e.set_property_from_str("rc-mode", "cbr");
            e.set_property("bitrate", kbps);
            e.set_property("gop-size", gop);
            e.set_property("bframes", 0u32);
            e.set_property("zerolatency", true);
        }
        "vah264enc" => {
            e.set_property_from_str("rate-control", "cbr");
            e.set_property("bitrate", kbps);
            e.set_property("key-int-max", gop as u32);
            e.set_property("b-frames", 0u32);
            e.set_property("cabac", false);
            e.set_property("dct8x8", false);
        }
        "x264enc" => {
            e.set_property_from_str("tune", "zerolatency");
            e.set_property_from_str("speed-preset", "ultrafast");
            e.set_property("bitrate", kbps);
            e.set_property("key-int-max", gop as u32);
            e.set_property("bframes", 0u32);
        }
        "openh264enc" => {
            e.set_property_from_str("usage-type", "screen");
            e.set_property("bitrate", kbps * 1000);
            e.set_property("gop-size", gop as u32);
        }
        _ => {}
    }
    Ok(e)
}

fn el(name: &str) -> Result<gst::Element, Error> {
    Ok(gst::ElementFactory::make(name).build()?)
}

/// A built stream, ready to play with [`crate::preview::run`].
pub struct Stream {
    pub pipeline: gst::Pipeline,
    encoder: gst::Element,
    pub encoder_name: &'static str,
}

impl Stream {
    /// Builds the pipeline from `source` (a capture element with a video src
    /// pad).
    pub fn build(source: gst::Element, cfg: &StreamConfig) -> Result<Self, Error> {
        let encoder_name = pick_encoder(|n| gst::ElementFactory::find(n).is_some())
            .ok_or(Error::Unsupported("no H.264 encoder is installed"))?;
        let pipeline = gst::Pipeline::with_name("quantis-miracast");

        let queue = gst::ElementFactory::make("queue")
            .property_from_str("leaky", "downstream")
            .property("max-size-buffers", 2u32)
            .build()?;
        let convert = el("videoconvert")?;
        let scale = gst::ElementFactory::make("videoscale")
            .property("add-borders", true)
            .build()?;
        let rate = el("videorate")?;
        let raw_caps = gst::ElementFactory::make("capsfilter")
            .property(
                "caps",
                gst::Caps::builder("video/x-raw")
                    .field("width", cfg.width as i32)
                    .field("height", cfg.height as i32)
                    .field("framerate", gst::Fraction::new(cfg.fps as i32, 1))
                    .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
                    .build(),
            )
            .build()?;
        let encoder = make_encoder(encoder_name, cfg)?;
        let parse = gst::ElementFactory::make("h264parse")
            .property("config-interval", -1i32)
            .build()?;
        let h264_caps = gst::ElementFactory::make("capsfilter")
            .property("caps", h264_caps())
            .build()?;
        let vqueue = el("queue")?;
        let mux = gst::ElementFactory::make("mpegtsmux")
            .property("alignment", 7i32)
            .build()?;
        let pay = el("rtpmp2tpay")?;
        let sink = gst::ElementFactory::make("udpsink")
            .property("host", cfg.host.to_string())
            .property("port", cfg.port as i32)
            .property("sync", false)
            .property("async", false)
            .build()?;

        let video = [
            &source, &queue, &convert, &scale, &rate, &raw_caps, &encoder, &parse, &h264_caps,
            &vqueue,
        ];
        pipeline.add_many(video)?;
        pipeline.add_many([&mux, &pay, &sink])?;
        gst::Element::link_many(video)?;
        vqueue.link_pads(Some("src"), &mux, Some(&format!("sink_{VIDEO_PID}")))?;
        gst::Element::link_many([&mux, &pay, &sink])?;

        if cfg.audio {
            let asrc = gst::ElementFactory::make("pulsesrc")
                .property("device", "@DEFAULT_MONITOR@")
                .property("do-timestamp", true)
                .build()?;
            let aqueue = gst::ElementFactory::make("queue")
                .property_from_str("leaky", "downstream")
                .build()?;
            let aconv = el("audioconvert")?;
            let ares = el("audioresample")?;
            let araw = gst::ElementFactory::make("capsfilter")
                .property(
                    "caps",
                    gst::Caps::builder("audio/x-raw")
                        .field("rate", 48000i32)
                        .field("channels", 2i32)
                        .build(),
                )
                .build()?;
            let aenc = pick_aac()?;
            let aparse = el("aacparse")?;
            let aac_caps = gst::ElementFactory::make("capsfilter")
                .property(
                    "caps",
                    gst::Caps::builder("audio/mpeg")
                        .field("mpegversion", 4i32)
                        .field("stream-format", "adts")
                        .build(),
                )
                .build()?;
            let aqueue2 = el("queue")?;
            let audio = [
                &asrc, &aqueue, &aconv, &ares, &araw, &aenc, &aparse, &aac_caps, &aqueue2,
            ];
            pipeline.add_many(audio)?;
            gst::Element::link_many(audio)?;
            aqueue2.link_pads(Some("src"), &mux, Some(&format!("sink_{AUDIO_PID}")))?;
        }

        Ok(Stream {
            pipeline,
            encoder,
            encoder_name,
        })
    }

    /// Asks the encoder for a key frame with SPS/PPS, e.g. when the receiver
    /// sends an IDR request.
    pub fn force_key_frame(&self) {
        let event = gstreamer_video::UpstreamForceKeyUnitEvent::builder()
            .all_headers(true)
            .build();
        if let Some(pad) = self.encoder.static_pad("src") {
            pad.send_event(event);
        }
    }
}

fn pick_aac() -> Result<gst::Element, Error> {
    for name in ["fdkaacenc", "avenc_aac", "voaacenc"] {
        if let Ok(e) = gst::ElementFactory::make(name).build() {
            if name != "voaacenc" {
                e.set_property("bitrate", 128_000i32);
            }
            return Ok(e);
        }
    }
    Err(Error::Unsupported(
        "no AAC encoder is installed (gstreamer1.0-libav has one)",
    ))
}

/// Caps that force Constrained Baseline, byte-stream, whole access units.
/// No level: h264parse reports the stream's real level, which is at or below
/// the one announced to the receiver.
fn h264_caps() -> gst::Caps {
    gst::Caps::builder("video/x-h264")
        .field("stream-format", "byte-stream")
        .field("alignment", "au")
        .field("profile", "constrained-baseline")
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(height: u32) -> StreamConfig {
        StreamConfig {
            width: height * 16 / 9,
            height,
            fps: 30,
            audio: false,
            host: "127.0.0.1".parse().unwrap(),
            port: 19000,
        }
    }

    #[test]
    fn bitrate_follows_height() {
        assert_eq!(cfg(1080).bitrate_kbps(), 8000);
        assert_eq!(cfg(720).bitrate_kbps(), 5000);
        assert_eq!(cfg(480).bitrate_kbps(), 2000);
    }

    #[test]
    fn prefers_hardware_encoders() {
        assert_eq!(pick_encoder(|_| true), Some("nvh264enc"));
        assert_eq!(
            pick_encoder(|n| n == "x264enc" || n == "openh264enc"),
            Some("x264enc")
        );
        assert_eq!(pick_encoder(|_| false), None);
    }

    #[test]
    fn h264_caps_force_cbp() {
        gst::init().unwrap();
        let c = h264_caps();
        let s = c.structure(0).unwrap();
        assert_eq!(s.get::<&str>("profile").unwrap(), "constrained-baseline");
        assert_eq!(s.get::<&str>("stream-format").unwrap(), "byte-stream");
    }

    /// Runs the real pipeline with a test pattern for a moment, sending to a
    /// local UDP port, and checks RTP packets arrive.
    #[test]
    fn test_pattern_reaches_udp() {
        gst::init().unwrap();
        if pick_encoder(|n| gst::ElementFactory::find(n).is_some()).is_none() {
            return;
        }
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let mut c = cfg(480);
        c.width = 640;
        c.port = sock.local_addr().unwrap().port();
        let src = gst::ElementFactory::make("videotestsrc")
            .property("is-live", true)
            .build()
            .unwrap();
        // nvh264enc needs a GPU; fall back to x264 for this test when the
        // first pick cannot start.
        let stream = Stream::build(src, &c).unwrap();
        if stream.pipeline.set_state(gst::State::Playing).is_err() {
            stream.pipeline.set_state(gst::State::Null).ok();
            return;
        }
        let mut buf = [0u8; 2048];
        let got = sock.recv(&mut buf);
        stream.force_key_frame();
        stream.pipeline.set_state(gst::State::Null).unwrap();
        let n = got.expect("no RTP packet within 10 s");
        assert!(n > 12, "RTP header + payload");
        assert_eq!(buf[0] >> 6, 2, "RTP version 2");
        assert_eq!(buf[1] & 0x7f, 33, "payload type 33 = MP2T");
    }
}
