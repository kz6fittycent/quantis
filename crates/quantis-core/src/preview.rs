//! Local preview: shows a capture in a window on this machine, to check
//! capture before casting.

use gstreamer as gst;
use gstreamer::prelude::*;

use crate::Error;

/// Builds `source ! queue ! videoconvert ! autovideosink`.
pub fn pipeline(source: gst::Element) -> Result<gst::Pipeline, Error> {
    let queue = gst::ElementFactory::make("queue").build()?;
    let convert = gst::ElementFactory::make("videoconvert").build()?;
    let sink = gst::ElementFactory::make("autovideosink")
        .property("sync", false)
        .build()?;
    let pipeline = gst::Pipeline::with_name("quantis-preview");
    pipeline.add_many([&source, &queue, &convert, &sink])?;
    gst::Element::link_many([&source, &queue, &convert, &sink])?;
    Ok(pipeline)
}

/// How a pipeline run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// End of stream (e.g. after Ctrl+C sent EOS).
    Eos,
    /// The preview window was closed.
    WindowClosed,
    /// The capture stopped, e.g. "Stop sharing" in the desktop's indicator.
    SourceGone,
}

/// Plays `pipeline` until it ends; blocks the calling thread.
pub fn run(pipeline: &gst::Pipeline) -> Result<End, Error> {
    let bus = pipeline.bus().expect("a pipeline always has a bus");
    pipeline.set_state(gst::State::Playing)?;
    let end = loop {
        let Some(msg) = bus.timed_pop(gst::ClockTime::NONE) else {
            continue;
        };
        match msg.view() {
            gst::MessageView::Eos(..) => break Ok(End::Eos),
            gst::MessageView::Error(err) => {
                let from = msg.src().map(|s| s.name().to_string()).unwrap_or_default();
                break classify_error(&from, &err.error().to_string(), err.debug().as_deref());
            }
            _ => {}
        }
    };
    pipeline.set_state(gst::State::Null)?;
    end
}

/// Turns the errors that mean "the user ended it" into a normal end.
fn classify_error(from: &str, message: &str, debug: Option<&str>) -> Result<End, Error> {
    let lower = message.to_lowercase();
    if lower.contains("output window was closed") {
        return Ok(End::WindowClosed);
    }
    if from.starts_with("pipewiresrc")
        && (lower.contains("stream ended") || lower.contains("disconnected"))
    {
        return Ok(End::SourceGone);
    }
    Err(Error::Pipeline(match debug {
        Some(d) => format!("{from}: {message} ({d})"),
        None => format!("{from}: {message}"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_close_is_a_normal_end() {
        assert_eq!(
            classify_error(
                "autovideosink0-actual-sink-wayland",
                "Output window was closed",
                None
            )
            .unwrap(),
            End::WindowClosed
        );
    }

    #[test]
    fn other_errors_are_errors() {
        let e = classify_error(
            "x264enc0",
            "Can not initialize x264 encoder.",
            Some("detail"),
        )
        .unwrap_err();
        assert_eq!(
            e.to_string(),
            "pipeline failed: x264enc0: Can not initialize x264 encoder. (detail)"
        );
    }

    #[test]
    fn builds_with_a_test_source() {
        gst::init().unwrap();
        let src = gst::ElementFactory::make("videotestsrc")
            .property("num-buffers", 1)
            .build()
            .unwrap();
        let p = pipeline(src).unwrap();
        assert_eq!(p.children().len(), 4);
    }
}
