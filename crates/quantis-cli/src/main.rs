//! `quantis`: cast your Linux desktop to any screen.

use anyhow::Result;
use clap::{Parser, Subcommand};
use quantis_core::doctor;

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
    Doctor,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Doctor => run_doctor(),
    }
}

fn run_doctor() -> Result<()> {
    let session = doctor::Session::from_env();
    println!(
        "session: {} on {}",
        session.kind.as_deref().unwrap_or("unknown"),
        session.desktop.as_deref().unwrap_or("unknown desktop")
    );
    if !session.is_wayland() {
        println!("note: not a Wayland session; capture still needs the screen-cast portal");
    }

    let checks = doctor::check_gstreamer()?;
    for c in &checks {
        println!("{c}");
    }
    if checks.iter().all(doctor::Check::ok) {
        println!("ready");
        Ok(())
    } else {
        anyhow::bail!("some required GStreamer elements are missing")
    }
}
