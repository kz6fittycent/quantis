//! Screen capture through the xdg-desktop-portal ScreenCast portal.
//!
//! The portal hands back a PipeWire remote (a file descriptor) and a node id;
//! GStreamer's `pipewiresrc` reads the video from there. This works the same on
//! GNOME, KDE, wlroots desktops and inside snap or Flatpak sandboxes.

use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};

use crate::Error;

/// What to capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A screen or a single window: the portal's picker offers both, like
    /// screen sharing in a video call.
    Screen,
    /// A new virtual monitor that exists only for the cast, e.g. slides on the
    /// TV while the laptop screen shows notes. The compositor gives it the
    /// size the stream asks for; without one, GNOME makes it 1x1.
    Virtual(Size),
}

/// A size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    /// 1920x1080, what most TVs and projectors take.
    pub const FULL_HD: Size = Size {
        width: 1920,
        height: 1080,
    };
}

impl std::str::FromStr for Size {
    type Err = String;

    /// Parses `1920x1080`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("expected WIDTHxHEIGHT such as 1920x1080, got {s:?}");
        let (w, h) = s.split_once(['x', 'X']).ok_or_else(bad)?;
        let (width, height): (u32, u32) =
            (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
        if !(16..=8192).contains(&width) || !(16..=8192).contains(&height) {
            return Err(format!(
                "size {width}x{height} is out of range (16 to 8192)"
            ));
        }
        Ok(Size { width, height })
    }
}

impl std::fmt::Display for Size {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

impl Source {
    fn portal_type(self) -> SourceType {
        match self {
            Source::Screen => SourceType::MONITOR | SourceType::WINDOW,
            Source::Virtual(_) => SourceType::VIRTUAL,
        }
    }

    /// Short name used in file names and messages.
    pub fn name(self) -> &'static str {
        match self {
            Source::Screen => "screen",
            Source::Virtual(_) => "virtual",
        }
    }
}

/// What the portal on this desktop supports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalInfo {
    pub version: u32,
    pub monitor: bool,
    pub window: bool,
    pub virtual_monitor: bool,
    pub cursor_embedded: bool,
}

/// Asks the ScreenCast portal what it supports. Fails when there is no portal
/// (no session bus, or no xdg-desktop-portal backend for this desktop).
pub async fn portal_info() -> Result<PortalInfo, Error> {
    let proxy = Screencast::new().await?;
    let types = proxy.available_source_types().await?;
    let cursors = proxy.available_cursor_modes().await?;
    Ok(PortalInfo {
        version: proxy.version(),
        monitor: types.contains(SourceType::MONITOR),
        window: types.contains(SourceType::WINDOW),
        virtual_monitor: types.contains(SourceType::VIRTUAL),
        cursor_embedded: cursors.contains(CursorMode::EMBEDDED),
    })
}

/// A running screen-cast session. Keep it alive for as long as the stream is
/// used; [`Capture::stop`] ends the portal session.
pub struct Capture {
    proxy: Screencast,
    session: Session<Screencast>,
    fd: OwnedFd,
    node_id: u32,
    size: Option<(i32, i32)>,
    restore_token: Option<String>,
    source: Source,
}

/// Caps that make the compositor size a virtual monitor.
fn virtual_caps(size: Size) -> gstreamer::Caps {
    gstreamer::Caps::builder("video/x-raw")
        .field("width", size.width as i32)
        .field("height", size.height as i32)
        .build()
}

impl Capture {
    /// Starts a session. With a valid `restore_token` from an earlier run the
    /// portal may skip its "choose a screen" dialog.
    pub async fn start(source: Source, restore_token: Option<&str>) -> Result<Self, Error> {
        let proxy = Screencast::new().await?;
        let available = proxy.available_source_types().await?;
        // Offer what the portal has of what we want; screens are the minimum.
        let wanted = source.portal_type() & available;
        let needed = match source {
            Source::Screen => SourceType::MONITOR,
            Source::Virtual(_) => SourceType::VIRTUAL,
        };
        if !wanted.contains(needed) {
            return Err(Error::Unsupported(match source {
                Source::Screen => "this desktop's portal cannot share screens",
                Source::Virtual(_) => "this desktop's portal cannot create virtual monitors",
            }));
        }
        let session = proxy.create_session(Default::default()).await?;
        proxy
            .select_sources(
                &session,
                SelectSourcesOptions::default()
                    .set_cursor_mode(CursorMode::EMBEDDED)
                    .set_sources(wanted)
                    .set_multiple(false)
                    .set_restore_token(restore_token)
                    .set_persist_mode(PersistMode::ExplicitlyRevoked),
            )
            .await?;
        let streams = proxy
            .start(&session, None, Default::default())
            .await?
            .response()?;
        let stream = streams.streams().first().ok_or(Error::NoStream)?.clone();
        let restore_token = streams.restore_token().map(str::to_owned);
        let fd = proxy
            .open_pipe_wire_remote(&session, Default::default())
            .await?;
        Ok(Capture {
            proxy,
            session,
            fd,
            node_id: stream.pipe_wire_node_id(),
            size: stream.size(),
            restore_token,
            source,
        })
    }

    /// PipeWire node id of the video stream.
    pub fn node_id(&self) -> u32 {
        self.node_id
    }

    /// Stream size in pixels, when the portal reports it.
    pub fn size(&self) -> Option<(i32, i32)> {
        self.size
    }

    /// Token to pass to the next [`Capture::start`] to skip the dialog.
    pub fn restore_token(&self) -> Option<&str> {
        self.restore_token.as_deref()
    }

    /// The capture as one GStreamer element with a video `src` pad:
    /// `pipewiresrc`, plus a size request for virtual monitors.
    pub fn source_element(&self) -> Result<gstreamer::Element, Error> {
        use gstreamer::prelude::*;
        let src = self.pipewiresrc()?;
        let bin = gstreamer::Bin::with_name("quantis-capture");
        bin.add(&src)?;
        let last = match self.source {
            Source::Screen => src,
            Source::Virtual(size) => {
                let filter = gstreamer::ElementFactory::make("capsfilter")
                    .property("caps", virtual_caps(size))
                    .build()?;
                bin.add(&filter)?;
                src.link(&filter)?;
                filter
            }
        };
        let pad = last
            .static_pad("src")
            .expect("source elements have a src pad");
        bin.add_pad(&gstreamer::GhostPad::with_target(&pad)?)?;
        Ok(bin.upcast())
    }

    fn pipewiresrc(&self) -> Result<gstreamer::Element, Error> {
        Ok(gstreamer::ElementFactory::make("pipewiresrc")
            .property("fd", self.fd.as_raw_fd())
            .property("path", self.node_id.to_string())
            // Resend the last frame when the screen is idle: virtual monitors
            // and still slides produce no new frames, and receivers want a
            // steady stream.
            .property("keepalive-time", 1000i32)
            .property("do-timestamp", true)
            .build()?)
    }

    /// Resolves when the desktop ends the session, e.g. "Stop sharing" in
    /// GNOME's top bar. The stream just stops then, so watch for this.
    pub async fn closed(&self) -> Result<(), Error> {
        use futures_util::StreamExt;
        let mut closed = self.session.receive_closed().await?;
        closed.next().await;
        Ok(())
    }

    /// Ends the portal session (removes the virtual monitor, if any).
    pub async fn stop(self) -> Result<(), Error> {
        self.session.close().await?;
        drop(self.proxy);
        Ok(())
    }
}

/// Where restore tokens are kept: `$XDG_STATE_HOME/quantis`, else
/// `~/.local/state/quantis`.
pub fn state_dir() -> Option<PathBuf> {
    state_dir_from(
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

fn state_dir_from(xdg_state: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg_state
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".local/state")))
        .map(|base| base.join("quantis"))
}

fn token_file(dir: &Path, source: Source) -> PathBuf {
    dir.join(format!("restore-{}.token", source.name()))
}

/// Reads the saved restore token for `source`, if there is one.
pub fn load_token(dir: &Path, source: Source) -> Option<String> {
    let token = std::fs::read_to_string(token_file(dir, source)).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// Saves the restore token for `source`, readable only by the user.
pub fn save_token(dir: &Path, source: Source, token: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir)?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(token_file(dir, source))?;
    writeln!(f, "{token}")
}

/// Deletes the saved restore token for `source`, so the next start shows the
/// portal dialog again.
pub fn forget_token(dir: &Path, source: Source) -> std::io::Result<()> {
    match std::fs::remove_file(token_file(dir, source)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sizes() {
        assert_eq!(
            "1280x720".parse::<Size>(),
            Ok(Size {
                width: 1280,
                height: 720
            })
        );
        assert_eq!(
            "3840X2160".parse::<Size>().unwrap().to_string(),
            "3840x2160"
        );
        assert!("1920".parse::<Size>().is_err());
        assert!("0x0".parse::<Size>().is_err());
        assert!("axb".parse::<Size>().is_err());
    }

    #[test]
    fn virtual_caps_ask_for_the_size() {
        gstreamer::init().unwrap();
        assert_eq!(
            virtual_caps(Size::FULL_HD).to_string(),
            "video/x-raw, width=(int)1920, height=(int)1080"
        );
    }

    #[test]
    fn state_dir_prefers_absolute_xdg_state_home() {
        assert_eq!(
            state_dir_from(Some("/x/state".into()), Some("/home/u".into())),
            Some(PathBuf::from("/x/state/quantis"))
        );
        // A relative XDG_STATE_HOME is invalid per the XDG spec: ignore it.
        assert_eq!(
            state_dir_from(Some("rel".into()), Some("/home/u".into())),
            Some(PathBuf::from("/home/u/.local/state/quantis"))
        );
        assert_eq!(state_dir_from(None, None), None);
    }

    #[test]
    fn token_round_trip_per_source() {
        let dir = std::env::temp_dir().join(format!("quantis-test-{}", std::process::id()));
        assert_eq!(load_token(&dir, Source::Screen), None);
        save_token(&dir, Source::Screen, "abc-123").unwrap();
        assert_eq!(load_token(&dir, Source::Screen).as_deref(), Some("abc-123"));
        assert_eq!(load_token(&dir, Source::Virtual(Size::FULL_HD)), None);
        let mode = std::fs::metadata(token_file(&dir, Source::Screen))
            .unwrap()
            .permissions();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(mode.mode() & 0o777, 0o600);
        forget_token(&dir, Source::Screen).unwrap();
        forget_token(&dir, Source::Screen).unwrap(); // missing file is fine
        assert_eq!(load_token(&dir, Source::Screen), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
