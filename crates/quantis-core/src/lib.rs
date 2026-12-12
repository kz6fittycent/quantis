//! Quantis core: screen capture, encoding, sessions and receiver discovery.
//!
//! Done so far: the system check (`doctor`), portal capture (`capture`) and a
//! local preview (`preview`). Protocol crates come in later milestones (see
//! `docs/KICKOFF.md`).

pub mod capture;
pub mod doctor;
pub mod p2p;
pub mod preview;
pub mod stream;

/// Errors from Quantis core.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("GStreamer could not start: {0}")]
    GStreamer(#[from] gstreamer::glib::Error),
    #[error("GStreamer: {0}")]
    GStreamerCall(#[from] gstreamer::glib::BoolError),
    #[error("GStreamer state change failed")]
    StateChange(#[from] gstreamer::StateChangeError),
    #[error("screen-cast portal: {0}")]
    Portal(#[from] ashpd::Error),
    #[error("the portal returned no stream")]
    NoStream,
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("pipeline failed: {0}")]
    Pipeline(String),
    #[error("NetworkManager: {0}")]
    Dbus(#[from] zbus::Error),
    #[error("Wi-Fi Direct: {0}")]
    P2p(String),
}
