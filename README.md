# Quantis

Cast your Linux desktop to any screen.

Quantis sends your desktop, or a virtual second screen, to a TV, monitor or streaming stick over the
network: Chromecast devices, Miracast TVs and displays, Miracast over Infrastructure (MICE), and
later AirPlay and DLNA receivers. It works on any Wayland desktop through the standard screen-cast
portal (GNOME, KDE, Sway and others), with audio, and has a one-click present mode for slides.

**Status:** early development. `quantis doctor` checks your system; casting is not there yet. See [docs/KICKOFF.md](docs/KICKOFF.md) for the plan.

## Building

Needs Rust 1.93+ and the GStreamer and PipeWire development packages. On Ubuntu:

    sudo apt install libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev gstreamer1.0-pipewire \
      gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly
    cargo build --release
    ./target/release/quantis doctor

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

Chromecast and Google Cast are trademarks of Google LLC. Miracast is a trademark of the Wi-Fi
Alliance. AirPlay is a trademark of Apple Inc. Quantis is not affiliated with any of them.
