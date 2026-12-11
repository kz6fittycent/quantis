# Quantis: notes for Claude

Rust Linux screen caster (Chromecast, Miracast, MICE, later AirPlay/DLNA). Public on GitHub:
kz6fittycent/quantis. Plan and milestones: `docs/KICKOFF.md`.

## Status

- 2026-12-11: repo created; kickoff doc only. Next: M0 scaffold (Cargo workspace, CI), then M2 Miracast to the Samsung TV visible from skyfire. Chromecast exists but is on a far TV; see KICKOFF test plan.

## Rules

- Build and test in the `dev` LXD container: `devbox cargo build` etc. Never install toolchains or
  `-dev` packages on the host.
- Commit and push to master freely; commits end with the Co-Authored-By trailer.
- Use protocol trademarks only to describe compatibility, never in names or logos.
- US spelling.
