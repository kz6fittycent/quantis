# Quantis kickoff

*Started 2026-12-11. Status: planning, no code yet.*

## Goal

Cast a Linux desktop to a TV, monitor or streaming stick over the network, with no cable. The main
use case is sharing a presentation in a meeting room or living room: open Quantis, pick the screen,
and present.

One app, any desktop (GNOME, KDE, Sway and other Wayland compositors), any common receiver.

## Why not an existing tool

- **GNOME Network Displays** (GPL-3.0, GStreamer, C) does Miracast, Miracast over Infrastructure
  (MICE) and Chromecast. Users report flaky Chromecast, Wi-Fi Direct only through wpa_supplicant
  (not iwd), and development is slow (0.92.1 is the newest release on Flathub). It is the closest
  reference design; Quantis is also GPL, so its approach can be studied and credited.
- **Deskreen** streams to a browser: works anywhere, but the TV needs a browser and latency is high.
- **No good AirPlay sender on Linux.** Linux AirPlay projects are receivers (UxPlay, RPiPlay).
- **KDE has no built-in "cast screen" option.**

Quantis aims to be the reliable, desktop-neutral option, with one discovery list across protocols.

## Scope

### In
- Mirror a monitor, or cast a **virtual second screen** (slides on the TV, notes on the laptop).
- Audio along with video.
- Receivers, in priority order:
  1. **Miracast** over Wi-Fi Direct (most TVs, incl. Samsung Smart View). First, because the
     test receiver is a Samsung TV in view of skyfire.
  2. **Chromecast** / Google Cast devices (LAN). Test device: a Chromecast on a TV upstairs/far away.
  3. **MICE** (Miracast over Infrastructure, TCP 7250): Windows-style meeting-room displays.
  4. **AirPlay 2** screen mirroring (research spike first, see Risks).
  5. **DLNA/UPnP** renderers (URL playback, high latency, last).
- Command-line tool and a small GUI with a tray icon. One-click **present mode**: virtual screen
  + do-not-disturb + keep the session awake.
- Works with **NetworkManager on both wpa_supplicant and iwd** backends.

### Out (for now)
- Receiving casts (Quantis is a sender only).
- X11-only capture paths. Wayland via the portal first; X11 sessions also expose the portal on
  GNOME/KDE, so this may come free.
- Windows/macOS.

## Architecture

```
 xdg-desktop-portal ScreenCast ──► PipeWire node ──► GStreamer pipeline ──► protocol sink
 (ashpd crate; monitor or                     (pipewiresrc → scale/convert →        (Cast, WFD/RTSP,
  virtual source)                              H.264 encoder → mux/payload)          MICE, AirPlay, DLNA)
 PipeWire audio (monitor of a
  "Quantis" virtual sink) ───────────────────► Opus/AAC/LPCM encoder ───┘

 Discovery: mDNS (_googlecast._tcp, _airplay._tcp, _display._tcp), SSDP (DLNA),
            Wi-Fi Direct peers via NetworkManager D-Bus (WifiP2P device)
```

- **Language:** Rust, edition 2024 (same as Sundial). Cargo workspace:
  - `quantis-core`: capture, encoding, session handling, discovery.
  - `quantis-proto-*`: one crate per protocol (cast, wfd, mice, airplay, dlna).
  - `quantis-cli`: `quantis list`, `quantis cast <receiver>`, `quantis present <receiver>`.
  - `quantis-gtk`: GTK4/libadwaita window + StatusNotifierItem tray (ksni). GNOME needs the
    AppIndicator extension for tray icons, so the window must work alone.
- **Media:** GStreamer via `gstreamer-rs`. Hardware encoders first (VA-API, NVENC on NVIDIA,
  V4L2 on ARM), x264 fallback. H.264 Constrained Baseline/High depending on receiver.
- **Screen capture:** `ashpd` for the ScreenCast portal, restore tokens so the "choose a screen"
  dialog does not appear every time. Virtual monitor = portal source type VIRTUAL (GNOME, KDE).
- **Discovery:** `mdns-sd` for mDNS, a small SSDP client, NetworkManager D-Bus (`zbus`) for P2P.
- **Chromecast:** CASTV2 (protobuf over TLS, port 8009). Phase 1 = Default Media Receiver playing
  a low-latency stream served by Quantis (simple, ~1-3 s latency). Phase 2 = Cast Streaming
  (the mirroring protocol Chrome uses, RTP based; reference: Chromium's Open Screen library,
  BSD licensed) for sub-second latency.
- **Miracast:** NetworkManager P2P connect → WFD RTSP (M1-M16 messages) → MPEG-TS over RTP,
  H.264 + LPCM/AAC. MICE reuses the same RTSP stack over TCP.

## Milestones

| # | Milestone | Done when |
|---|-----------|-----------|
| M0 | Scaffold | Cargo workspace, CI (build, clippy, tests, Grype), README, GPL-3.0 |
| M1 | Capture | `quantis preview` shows the portal stream in a local window; virtual screen works on GNOME and KDE |
| M2 | Miracast | Mirrors to the Samsung TV over Wi-Fi Direct from skyfire's wireless card, on wpa_supplicant and iwd |
| M3 | Chromecast, simple | Desktop + audio plays on a Chromecast via Default Media Receiver (Chromecast moved to the Samsung TV's HDMI for testing, or checked remotely) |
| M4 | GUI + present mode | Tray + window, one list of all receivers, one-click present |
| M5 | Packaging | Snap, .deb, .rpm, built by CI (Sundial pattern) |
| M6 | MICE | Works against a MICE sink (Windows 11 "Wireless Display" receiver, or a test receiver) |
| M7 | Cast Streaming | Sub-second latency on Chromecast |
| M8 | AirPlay spike | Decide go/no-go on AirPlay 2 mirroring |
| M9 | DLNA | URL playback to DLNA renderers |

## Test plan

- **Hosts:** skyfire (Ubuntu, GNOME/Wayland, NVIDIA → NVENC, has a wireless card for Wi-Fi Direct).
  Also a KDE session (VM or second machine) for desktop neutrality.
- **Receivers:** Samsung TV just outside the door of the room skyfire is in, visible from skyfire: the main test target
  (Miracast/Smart View; AirPlay 2 on 2018+ models). The house also has Samsung TVs from 2015
  (UN40JU6100, Miracast only), 2020 and 2021. A Chromecast exists, on a TV far from skyfire
  (stairs). For M3, plug it into the Samsung TV near skyfire for the visual checks; for routine
  runs, verify without looking: the Cast receiver reports app and media status (PLAYING, position
  advancing), and Home Assistant's Cast entity shows the same.
  Windows 11 PC as a MICE receiver if available.
- **Builds/tests** run in the `dev` LXD container via `devbox` (GStreamer and PipeWire `-dev`
  packages installed there). Casting tests run on the real desktop session.
- Unit tests for protocol message parsing (RTSP/WFD, CASTV2) with recorded fixtures; an
  integration test that pushes a GStreamer test pattern through each sink.

## Risks

- **AirPlay screen mirroring** needs Apple's FairPlay handshake and HomeKit-style pairing. Senders
  are rare outside Apple; it may be impractical or legally awkward. Spike before committing.
- **Wi-Fi Direct** depends on the Wi-Fi driver and on NetworkManager's P2P support; concurrent
  station + P2P may not work on every card.
- **Cast Streaming** is not formally documented; Open Screen is the reference.
- **Snap confinement:** portal capture works strictly confined; P2P needs the `network-manager`
  plug, which needs store approval. Classic confinement is the fallback.
- **Trademarks:** Chromecast, Google Cast, Miracast, AirPlay are others' marks. Use them only to
  describe compatibility ("casts to Chromecast devices"), never in the product name or logo.
- **Name:** ID Quantique sells an unrelated hardware RNG called "Quantis"; different market, noted.

## UI language

Quantum theme: the connect button says **"Entangle"**, disconnect says **"Decohere"** (with plain
tooltips: "Start casting" / "Stop casting").

## Open questions

- Chromecast testing: move the Chromecast to the Samsung TV near skyfire for M3, or keep it where it is and rely on status checks?
- Snap: strict with `network-manager`, or classic like Sundial?
- Tagline / icon.
