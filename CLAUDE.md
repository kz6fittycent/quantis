# Quantis: notes for Claude

Rust Linux screen caster (Chromecast, Miracast, MICE, later AirPlay/DLNA). Public on GitHub:
kz6fittycent/quantis. Plan and milestones: `docs/KICKOFF.md`.

## Status

- 2026-12-11: M0 done: workspace (quantis-core, quantis-cli → `quantis` binary), `quantis doctor` checks GStreamer elements + session, CI (fmt, clippy, test, doctor) + Grype. Next: M1 capture (`quantis preview` via ashpd + pipewiresrc), then M2 Miracast to the Samsung TV visible from skyfire. Chromecast exists but is on a far TV; see KICKOFF test plan.

## Rules

- Build and test in the `dev` LXD container: `devbox cargo build` etc. Never install toolchains or
  `-dev` packages on the host.
- Commit and push to master freely; commits end with the Co-Authored-By trailer.
- Packaging: strict snap, Flatpak, deb, rpm. NEVER classic confinement (user rule, 2026-12-11); no Docker.
- Use protocol trademarks only to describe compatibility, never in names or logos.
- US spelling.
