//! Quantis core: screen capture, encoding, sessions and receiver discovery.
//!
//! Milestone M0 has only the system check (`doctor`); capture and the
//! protocol crates come in later milestones (see `docs/KICKOFF.md`).

pub mod doctor;

/// Errors from Quantis core.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("GStreamer could not start: {0}")]
    GStreamer(#[from] gstreamer::glib::Error),
}
