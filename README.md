# pi-radio

Internet radio on a Raspberry Pi Zero 2 W. [mpd](https://www.musicpd.org/)
plays the streams; this Rust controller drives a 1.8" ST7735S display and two
rotary encoders. A Telegram bot lives in a separate repo,
[pi-bot](https://github.com/DGPRoman/pi-bot).

- Left knob: volume. Press: radio ↔ clock with the weather (the radio keeps
  playing). Hold 1.5 s: settings (again, or 10 min idle: close).
- Right knob: browse stations. The highlighted one starts after 2.5 s, or on
  press. Press when not browsing: play/stop.
- Settings: the screen shows an address and a QR code; open it on a phone to
  edit the stations, Wi-Fi networks, the weather place and the screen colors.
  The page runs only while settings are open. With no known Wi-Fi in reach the
  radio starts its own network, `pi-radio-setup`, and shows its password.
- Resumes the last station at boot; restarts a dropped stream with backoff
  (1 s up to 30 s) unless you pressed stop.

## Hardware

Raspberry Pi Zero 2 W, MAX98357A I2S amplifier (no analog audio path, so no
ground-loop hum), 1.8" 128x160 ST7735S SPI display, two HW-040 encoders, one
5 V 3 A supply. Pin table and power notes: [docs/SETUP.md](docs/SETUP.md#7-wiring).

![Wiring diagram](docs/wiring.svg)

## Setup

[docs/SETUP.md](docs/SETUP.md): SD card, first boot, provisioning, deploy.
In short:

```bash
scripts/provision.sh pi@pi-radio.local   # mpd, ALSA dmix, trimmed services
scripts/deploy.sh pi@pi-radio.local      # cross-build in Docker, install, restart
```

## Architecture

```
encoders ─▶ kernel rotary-encoder / gpio-key ─▶ evdev ─┐
                                                       ├─▶ App (state machine) ─▶ View ─▶ ST7735S
mpd idle (player, mixer, playlist) ────────────────────┤         │
settings page (while open) · weather (Open-Meteo) ─────┘         │
                                                                 ▼
                                             mpd over /run/mpd/socket ─▶ ALSA dmix ─▶ MAX98357A
```

- `src/app.rs`: the logic (volume, browsing, watchdog). Talks to a `Player`
  trait and takes time as an argument, so it is unit-tested without mpd.
- `src/mpd.rs`: minimal mpd protocol client; implements `Player`, reconnects.
- `src/input.rs`: one thread per input device; the kernel decodes the encoders.
- `src/ui.rs`, `src/lcd.rs`: draw into a framebuffer, flush it over SPI in one go.
- `src/web.rs` + `web/`: the settings pages (tiny_http, plain HTML/JS built
  into the binary). `src/stations.rs` edits mpd's `stations.m3u`,
  `src/wifi.rs` wraps `nmcli`, `src/settings.rs` keeps colors and the place
  in `/var/lib/pi-radio/settings.json`, `src/weather.rs` fetches the forecast.
- `provision/`: everything installed on the Pi, as plain files plus `setup.sh`.

mpd is the only process that touches audio, behind ALSA dmix, so the bot or a
future notification sound can play alongside it. mpd listens only locally.

## Development

No Rust toolchain needed on the host: `scripts/cargo.sh` runs cargo in a
Docker image (`docker/Dockerfile.cross`) with the aarch64 cross-linker.

```bash
scripts/cargo.sh test
scripts/cargo.sh clippy --all-targets -- -D warnings
scripts/cargo.sh build --release --target aarch64-unknown-linux-gnu
scripts/cargo.sh run -- --render-demo target/demo   # screens as PPM images
```

## License

MIT
