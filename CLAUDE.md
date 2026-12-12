# Quantis: notes for Claude

Rust Linux screen caster (Chromecast, Miracast, MICE, later AirPlay/DLNA). Public on GitHub:
kz6fittycent/quantis. Plan and milestones: `docs/KICKOFF.md`.

## WHERE WE STOPPED (2026-12-11, user: "we'll pick this up again")

- Done: M0 scaffold, M1 capture (GNOME), M2 Miracast to the Samsung Q70AA (works, user-tested).
- Next, user to choose: M4 GUI + tray + present mode ("Entangle" button) [my recommendation],
  M3 Chromecast (Chromecast is on a far TV; move it to the near Samsung for visual checks), or lag tuning.
- Loose ends: skyfire Wi-Fi radio is ON and kilo7 autoconnect OFF for testing (undo in
  ~/memory/2026-12-11.md when Quantis testing wraps up); KDE test of M1; snap `network-manager`
  plug vs host NetworkManager (M5); LPCM-only sinks get no audio yet.
- Run a cast: `devbox cargo build`, then on the HOST `./target/debug/quantis cast q70`
  (TV in Screen Mirroring mode; `--forget` to re-pick the window, `--virtual` for a second screen).

## Status

- 2026-12-11: M0 done (workspace, `quantis doctor` [GStreamer + portal; `--skip-portal` in CI], CI + Grype).
- 2026-12-11: M1 on GNOME: `quantis preview` offers screens AND windows in one portal picker (like Tala), ends cleanly on the portal Closed signal (GNOME "Stop sharing"; before this the preview froze), glimagesink on Wayland; mirror tested OK on skyfire; `--virtual` (default `--size 1920x1080`) creates Meta-0 at x=1920 and removes it on close. GOTCHA: without a size capsfilter GNOME makes the virtual monitor 1x1 (black preview). Tested by the user 2026-12-11: single-window share (Plexamp) OK, stop from the GNOME top bar ends cleanly. M1 DONE on GNOME; still open: KDE test (VM), user never confirmed a window dragged onto the virtual monitor shows in its preview. autovideosink picks xvimagesink (XWayland) on GNOME: fine for preview.
- Testing: build in devbox, RUN ON THE HOST (`./target/debug/quantis ...`): the container has its own session bus, so the portal is unreachable there. Host and dev are both Ubuntu 26.04, same GStreamer 1.28.2.
- 2026-12-11: M2 first real cast WORKS: `quantis cast q70` → Samsung Q70AA 65" (2021, WFD sink, port 7236). skyfire became P2P GO (p2p-wlp5s0-0, 10.42.0.1, NM shared), TV 10.42.0.199; UFW did NOT block (no rule needed). TV caps: video `40 00 01 10 000001e3 0f3fffff 00000fff ...` (CBP, level 4.2, CEA incl. 1080p30), audio LPCM+AAC, RTP 19000. Sent 1080p30 nvh264enc 8 Mbit/s + AAC; keepalives OK; Ctrl+C → TEARDOWN trigger → TV TEARDOWN → link down, all clean. `QUANTIS_RTSP_LOG=1` dumps RTSP. User report: sound works, picture clear and smooth, "a tiny bit of lag" (likely the TV's own buffer; ideas: mpegtsmux latency, drop videorate). M2 DONE except: NM-polkit/snap plug check; LPCM fallback; Wi-Fi on skyfire must be undone after M2 (see ~/memory/2026-12-11.md).
- Next (was M2) Miracast to the Samsung TV visible from skyfire. Chromecast exists but is on a far TV; see KICKOFF test plan.

## Rules

- Build and test in the `dev` LXD container: `devbox cargo build` etc. Never install toolchains or
  `-dev` packages on the host.
- Commit and push to master freely; commits end with the Co-Authored-By trailer.
- Packaging: strict snap, Flatpak, deb, rpm. NEVER classic confinement (user rule, 2026-12-11); no Docker.
- Use protocol trademarks only to describe compatibility, never in names or logos.
- US spelling.
