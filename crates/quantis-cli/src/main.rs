//! `quantis`: cast your Linux desktop to any screen.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use gstreamer::prelude::*;
use quantis_core::capture::{self, Capture, Source};
use quantis_core::{doctor, preview};

mod cast;

#[derive(Parser)]
#[command(
    name = "quantis",
    version,
    about = "Cast your Linux desktop to any screen"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check that this system has what Quantis needs.
    Doctor {
        /// Skip the screen-cast portal check (for headless CI).
        #[arg(long)]
        skip_portal: bool,
    },
    /// Show the screen capture in a local window, to check capture works.
    Preview {
        /// Capture a new virtual monitor instead of picking a screen or window.
        #[arg(long = "virtual")]
        virtual_monitor: bool,
        /// Size of the virtual monitor.
        #[arg(long, default_value = "1920x1080", requires = "virtual_monitor")]
        size: capture::Size,
        /// Ask again what to share, instead of reusing the last choice.
        #[arg(long)]
        forget: bool,
    },
    /// List Miracast receivers nearby (Wi-Fi Direct).
    List {
        /// How long to scan, in seconds.
        #[arg(long, default_value_t = 10)]
        seconds: u32,
    },
    /// Cast to a receiver: part of its name (as `quantis list` shows) or its
    /// MAC address.
    Cast {
        receiver: String,
        /// Cast a new virtual monitor instead of picking a screen or window.
        #[arg(long = "virtual")]
        virtual_monitor: bool,
        /// Size of the virtual monitor.
        #[arg(long, default_value = "1920x1080", requires = "virtual_monitor")]
        size: capture::Size,
        /// Highest video height to send (1080, 720 or 480).
        #[arg(long, default_value_t = 1080)]
        max_height: u32,
        /// Do not send audio.
        #[arg(long)]
        no_audio: bool,
        /// Ask again what to share, instead of reusing the last choice.
        #[arg(long)]
        forget: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Doctor { skip_portal } => run_doctor(skip_portal).await,
        Command::Preview {
            virtual_monitor,
            size,
            forget,
        } => {
            let source = if virtual_monitor {
                Source::Virtual(size)
            } else {
                Source::Screen
            };
            run_preview(source, forget).await
        }
        Command::List { seconds } => cast::list(seconds).await,
        Command::Cast {
            receiver,
            virtual_monitor,
            size,
            max_height,
            no_audio,
            forget,
        } => {
            let source = if virtual_monitor {
                Source::Virtual(size)
            } else {
                Source::Screen
            };
            cast::cast(&receiver, source, forget, max_height, !no_audio).await
        }
    }
}

/// Starts a capture, reusing and saving the portal's restore token.
pub(crate) async fn start_capture(source: Source, forget: bool) -> Result<Capture> {
    let state = capture::state_dir();
    if forget && let Some(dir) = &state {
        capture::forget_token(dir, source).context("could not delete the saved screen choice")?;
    }
    let token = state
        .as_deref()
        .and_then(|d| capture::load_token(d, source));
    let cap = Capture::start(source, token.as_deref())
        .await
        .context("screen capture did not start")?;
    if let (Some(dir), Some(t)) = (&state, cap.restore_token())
        && let Err(e) = capture::save_token(dir, source, t)
    {
        eprintln!("warning: could not save the screen choice: {e}");
    }
    Ok(cap)
}

async fn run_doctor(skip_portal: bool) -> Result<()> {
    let session = doctor::Session::from_env();
    println!(
        "session: {} on {}",
        session.kind.as_deref().unwrap_or("unknown"),
        session.desktop.as_deref().unwrap_or("unknown desktop")
    );
    if !session.is_wayland() {
        println!("note: not a Wayland session; capture still needs the screen-cast portal");
    }

    let mut ok = true;
    let portal = if skip_portal {
        println!("skipped screen-cast portal check");
        None
    } else {
        Some(capture::portal_info().await)
    };
    match portal {
        None => {}
        Some(Ok(p)) => {
            let yes = |b| if b { "yes" } else { "no" };
            println!(
                "ok      screen-cast portal v{}: monitors {}, windows {}, virtual monitors {}",
                p.version,
                yes(p.monitor),
                yes(p.window),
                yes(p.virtual_monitor)
            );
            if !p.monitor {
                ok = false;
                println!("MISSING the portal cannot share monitors");
            }
        }
        Some(Err(e)) => {
            ok = false;
            println!("MISSING screen-cast portal: {e}");
            println!("        install xdg-desktop-portal and the backend for your desktop");
        }
    }

    let checks = doctor::check_gstreamer()?;
    for c in &checks {
        println!("{c}");
    }
    ok &= checks.iter().all(doctor::Check::ok);
    if ok {
        println!("ready");
        Ok(())
    } else {
        anyhow::bail!("this system is missing something Quantis needs (see above)")
    }
}

async fn run_preview(source: Source, forget: bool) -> Result<()> {
    gstreamer::init()?;
    let cap = start_capture(source, forget).await?;
    match cap.size() {
        Some((w, h)) => println!(
            "capturing {} ({w}x{h}), PipeWire node {}",
            source.name(),
            cap.node_id()
        ),
        None => println!(
            "capturing {}, PipeWire node {}",
            source.name(),
            cap.node_id()
        ),
    }
    println!("close the window or press Ctrl+C to stop");

    let pipeline = preview::pipeline(cap.source_element()?)?;
    let runner = {
        let pipeline = pipeline.clone();
        tokio::task::spawn_blocking(move || preview::run(&pipeline))
    };
    let mut runner = std::pin::pin!(runner);
    let mut closed_by_desktop = false;
    let end = tokio::select! {
        r = &mut runner => r?,
        _ = tokio::signal::ctrl_c() => {
            pipeline.send_event(gstreamer::event::Eos::new());
            finish(&pipeline, runner).await?
        }
        _ = cap.closed() => {
            closed_by_desktop = true;
            preview::request_stop(&pipeline);
            runner.await?
        }
    };
    if !closed_by_desktop {
        cap.stop().await.ok();
    }
    match end? {
        _ if closed_by_desktop => println!("sharing was stopped from the desktop"),
        preview::End::Eos | preview::End::WindowClosed => println!("stopped"),
        preview::End::SourceGone => println!("sharing was stopped from the desktop"),
    }
    Ok(())
}

/// Waits for a pipeline sent EOS to end; forces it after 3 s, since a live
/// source that stopped producing never passes EOS on.
async fn finish(
    pipeline: &gstreamer::Pipeline,
    mut runner: std::pin::Pin<
        &mut tokio::task::JoinHandle<Result<preview::End, quantis_core::Error>>,
    >,
) -> Result<Result<preview::End, quantis_core::Error>> {
    match tokio::time::timeout(std::time::Duration::from_secs(3), &mut runner).await {
        Ok(r) => Ok(r?),
        Err(_) => {
            preview::request_stop(pipeline);
            Ok(runner.await?)
        }
    }
}
