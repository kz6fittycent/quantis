//! `quantis`: cast your Linux desktop to any screen.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use gstreamer::prelude::*;
use quantis_core::capture::{self, Capture, Source};
use quantis_core::{doctor, preview};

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
        /// Capture a new virtual monitor instead of mirroring a screen.
        #[arg(long = "virtual")]
        virtual_monitor: bool,
        /// Size of the virtual monitor.
        #[arg(long, default_value = "1920x1080", requires = "virtual_monitor")]
        size: capture::Size,
        /// Ask again which screen to share, instead of reusing the last choice.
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
                Source::Monitor
            };
            run_preview(source, forget).await
        }
    }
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
    let end = tokio::select! {
        r = &mut runner => r?,
        _ = tokio::signal::ctrl_c() => {
            pipeline.send_event(gstreamer::event::Eos::new());
            runner.await?
        }
    };
    cap.stop().await.ok();
    match end? {
        preview::End::Eos | preview::End::WindowClosed => println!("stopped"),
        preview::End::SourceGone => println!("sharing was stopped from the desktop"),
    }
    Ok(())
}
