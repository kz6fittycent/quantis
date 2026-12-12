# Quantis: notes for Claude

Rust Linux screen caster (Chromecast, Miracast, MICE, later AirPlay/DLNA). Public on GitHub:
kz6fittycent/quantis. Plan and milestones: `docs/KICKOFF.md`.

## Status

- 2026-12-11: M0 done (workspace, `quantis doctor` [GStreamer + portal; `--skip-portal` in CI], CI + Grype).
- 2026-12-11: M1 on GNOME: `quantis preview` offers screens AND windows in one portal picker (like Tala), ends cleanly on the portal Closed signal (GNOME "Stop sharing"; before this the preview froze), glimagesink on Wayland; mirror tested OK on skyfire; `--virtual` (default `--size 1920x1080`) creates Meta-0 at x=1920 and removes it on close. GOTCHA: without a size capsfilter GNOME makes the virtual monitor 1x1 (black preview). Tested by the user 2026-12-11: single-window share (Plexamp) OK, stop from the GNOME top bar ends cleanly. M1 DONE on GNOME; still open: KDE test (VM), user never confirmed a window dragged onto the virtual monitor shows in its preview. autovideosink picks xvimagesink (XWayland) on GNOME: fine for preview.
- Testing: build in devbox, RUN ON THE HOST (`./target/debug/quantis ...`): the container has its own session bus, so the portal is unreachable there. Host and dev are both Ubuntu 26.04, same GStreamer 1.28.2.
- Next: M2 Miracast to the Samsung TV visible from skyfire. Chromecast exists but is on a far TV; see KICKOFF test plan.

## Rules

- Build and test in the `dev` LXD container: `devbox cargo build` etc. Never install toolchains or
  `-dev` packages on the host.
- Commit and push to master freely; commits end with the Co-Authored-By trailer.
- Packaging: strict snap, Flatpak, deb, rpm. NEVER classic confinement (user rule, 2026-12-11); no Docker.
- Use protocol trademarks only to describe compatibility, never in names or logos.
- US spelling.
