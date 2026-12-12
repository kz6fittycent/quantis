//! Wi-Fi Display (Miracast) source for Quantis: the RTSP control session and
//! capability negotiation. The media stream itself is built in quantis-core.

pub mod params;
pub mod rtsp;
pub mod session;

/// Errors from the Wi-Fi Display session.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol: {0}")]
    Protocol(String),
    #[error("the receiver refused {0} (status {1})")]
    Refused(String, u16),
    #[error("no answer from the receiver to {0}")]
    Timeout(String),
    #[error("the receiver closed the connection")]
    Closed,
}
