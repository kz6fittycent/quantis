//! `quantis list` and `quantis cast`: Miracast over Wi-Fi Direct.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use gstreamer::prelude::*;
use quantis_core::capture::Source;
use quantis_core::p2p::{P2pDevice, Peer};
use quantis_core::preview;
use quantis_core::stream::{Stream, StreamConfig};
use quantis_wfd::session::{self, Event};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

/// RTSP control port we announce in our Wi-Fi Display IEs.
const RTSP_PORT: u16 = 7236;

async fn device() -> Result<P2pDevice> {
    P2pDevice::find()
        .await
        .context("could not talk to NetworkManager")?
        .ok_or_else(|| {
            anyhow!(
                "no Wi-Fi Direct device: turn Wi-Fi on (nmcli radio wifi on); \
                 NetworkManager must use wpa_supplicant, not iwd"
            )
        })
}

fn describe(p: &Peer) -> String {
    match p.wfd {
        Some(w) if w.is_sink() => format!(
            "{}  [{}]  signal {}%  Miracast{}",
            p.name,
            p.hw_address,
            p.strength,
            if w.available { "" } else { " (busy)" }
        ),
        _ => format!(
            "{}  [{}]  signal {}%  (not a Miracast receiver)",
            p.name, p.hw_address, p.strength
        ),
    }
}

pub async fn list(seconds: u32) -> Result<()> {
    let dev = device().await?;
    println!("scanning for {seconds} s...");
    let peers = dev.scan(seconds).await?;
    if peers.is_empty() {
        println!("nothing found; put the TV in screen-mirroring mode and try again");
    }
    let (sinks, others): (Vec<_>, Vec<_>) = peers.iter().partition(|p| p.is_miracast_sink());
    for p in sinks.iter().chain(others.iter()) {
        println!("{}", describe(p));
    }
    Ok(())
}

/// Scans until a Miracast receiver matching `query` shows up (20 s at most).
async fn find_receiver(dev: &P2pDevice, query: &str) -> Result<Peer> {
    let pick = |peers: Vec<Peer>| {
        peers
            .into_iter()
            .find(|p| p.is_miracast_sink() && p.matches(query))
    };
    if let Some(p) = pick(dev.peers().await?) {
        return Ok(p);
    }
    let scan = dev.scan(1);
    scan.await?;
    for _ in 0..20 {
        if let Some(p) = pick(dev.peers().await?) {
            return Ok(p);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!("no Miracast receiver matching {query:?} found; run `quantis list` to see what is nearby")
}

pub async fn cast(
    query: &str,
    source: Source,
    forget: bool,
    max_height: u32,
    audio: bool,
) -> Result<()> {
    gstreamer::init()?;
    let dev = device().await?;
    println!("looking for {query:?}...");
    let peer = find_receiver(&dev, query).await?;
    println!("found {}", describe(&peer));

    let cap = crate::start_capture(source, forget).await?;
    println!("connecting over Wi-Fi Direct (accept the prompt on the TV if it asks)...");
    let link = match dev.connect(&peer).await {
        Ok(l) => l,
        Err(e) => {
            cap.stop().await.ok();
            return Err(e.into());
        }
    };
    println!("connected: {} is {}", link.interface, link.address);

    let result = serve(&link, &cap, max_height, audio).await;
    cap.stop().await.ok();
    link.disconnect().await.ok();
    result
}

async fn serve(
    link: &quantis_core::p2p::P2pLink,
    cap: &quantis_core::capture::Capture,
    max_height: u32,
    audio: bool,
) -> Result<()> {
    let listener = TcpListener::bind((link.address, RTSP_PORT))
        .await
        .with_context(|| format!("could not listen on {}:{RTSP_PORT}", link.address))?;
    println!("waiting for the TV to connect back...");
    let (tcp, from) = tokio::time::timeout(Duration::from_secs(30), listener.accept())
        .await
        .map_err(|_| {
            anyhow!(
                "the TV did not connect to {}:{RTSP_PORT} within 30 s. If a firewall is on, \
                 allow it: sudo ufw allow in on {} to any port {RTSP_PORT} proto tcp",
                link.address,
                link.interface
            )
        })??;
    println!("TV connected from {from}; negotiating");

    let (tx, mut events) = mpsc::channel(8);
    let (stop_tx, stop_rx) = watch::channel(false);
    let config = session::Config {
        source_ip: link.address,
        max_height,
        audio,
    };
    let mut session = tokio::spawn(session::run(tcp, config, tx, stop_rx));
    let mut stream: Option<Stream> = None;
    let mut runner: Option<tokio::task::JoinHandle<Result<preview::End, quantis_core::Error>>> =
        None;
    let mut ctrl_c = std::pin::pin!(tokio::signal::ctrl_c());
    let mut closed = std::pin::pin!(cap.closed());

    let outcome: Result<()> = loop {
        let runner_done = async {
            match runner.as_mut() {
                Some(h) => h.await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            ev = events.recv() => match ev {
                Some(Event::Play(p)) if stream.is_none() => {
                    let cfg = StreamConfig {
                        width: p.video.mode.width,
                        height: p.video.mode.height,
                        fps: p.video.mode.fps,
                        audio: p.audio.is_some(),
                        host: p.sink,
                        port: p.rtp_port,
                    };
                    let s = Stream::build(cap.source_element()?, &cfg)?;
                    println!(
                        "casting {}x{}@{} ({}, {} kbit/s{}) to {}:{}; Ctrl+C to stop",
                        cfg.width, cfg.height, cfg.fps, s.encoder_name, cfg.bitrate_kbps(),
                        if cfg.audio { ", AAC audio" } else { ", no audio" },
                        cfg.host, cfg.port
                    );
                    let pipeline = s.pipeline.clone();
                    runner = Some(tokio::task::spawn_blocking(move || preview::run(&pipeline)));
                    stream = Some(s);
                }
                Some(Event::IdrRequest) => {
                    if let Some(s) = &stream {
                        s.force_key_frame();
                    }
                }
                Some(_) => {}
                None => {}
            },
            r = &mut session => {
                break match r? {
                    Ok(()) => {
                        println!("the TV ended the session");
                        Ok(())
                    }
                    Err(e) => Err(anyhow!(e).context("Miracast session failed")),
                };
            }
            r = runner_done => {
                runner = None;
                let _ = stop_tx.send(true);
                break match r? {
                    Ok(_) => Ok(()),
                    Err(e) => Err(anyhow!(e).context("streaming failed")),
                };
            }
            _ = &mut ctrl_c => {
                println!("stopping...");
                let _ = stop_tx.send(true);
                let _ = tokio::time::timeout(Duration::from_secs(5), &mut session).await;
                break Ok(());
            }
            _ = &mut closed => {
                println!("sharing was stopped from the desktop");
                let _ = stop_tx.send(true);
                let _ = tokio::time::timeout(Duration::from_secs(5), &mut session).await;
                break Ok(());
            }
        }
    };

    if let Some(s) = &stream {
        preview::request_stop(&s.pipeline);
        s.pipeline.set_state(gstreamer::State::Null).ok();
    }
    if let Some(h) = runner {
        let _ = tokio::time::timeout(Duration::from_secs(3), h).await;
    }
    session.abort();
    outcome
}
