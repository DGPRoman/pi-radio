# pi-radio

Internet radio on a Raspberry Pi Zero 2 W: mpd plays the streams, this
controller drives a 1.8" ST7735S display and two rotary encoders.

| Part | Pins (BCM) |
|---|---|
| MAX98357A I2S amp | BCLK 18, LRCLK 19, DIN 21 |
| ST7735S 128x160 (SPI0) | SCK 11, MOSI 10, CS 8, DC 24, RST 25, LED 13 |
| Left encoder: volume, press = play/stop | A 17, B 27, SW 22 |
| Right encoder: stations, press = choose | A 5, B 6, SW 26 |

Power the HW-040 encoders from 3.3 V: their pull-ups go to VCC.

## Pi setup

Raspberry Pi OS Lite 64-bit (Trixie). `/boot/firmware/config.txt`:

```
dtparam=spi=on
dtparam=audio=off
dtoverlay=disable-bt
dtoverlay=max98357a
# left encoder -> REL_X, button KEY_PLAYPAUSE
dtoverlay=rotary-encoder,pin_a=17,pin_b=27,relative_axis=1,linux_axis=0,steps-per-period=2
dtoverlay=gpio-key,gpio=22,active_low=1,gpio_pull=2,keycode=164,label="PLAYPAUSE"
# right encoder -> REL_Y, button KEY_ENTER
dtoverlay=rotary-encoder,pin_a=5,pin_b=6,relative_axis=1,linux_axis=1,steps-per-period=2
dtoverlay=gpio-key,gpio=26,active_low=1,gpio_pull=2,keycode=28,label="ENTER"
```

Then, from this repo on the desktop:

```
scripts/provision.sh pi-radio.local   # mpd, ALSA dmix, services, radio user
scripts/deploy.sh pi-radio.local      # cross-build in Docker, install, restart
```

`provision/setup.sh` installs mpd (local socket only), an ALSA `default`
that goes through dmix at 48 kHz, logs in RAM, Wi-Fi power save off, and
disables services the radio does not need. Stations live in
`provision/files/stations.m3u` (`#EXTINF` name, then URL).

## Build

`scripts/cargo.sh` runs cargo in a Docker image with the aarch64 toolchain,
so nothing needs installing on the host:

```
scripts/cargo.sh test
scripts/cargo.sh build --release --target aarch64-unknown-linux-gnu
scripts/cargo.sh run -- --render-demo target/demo   # screens as PPM, no hardware
```

## Display tuning

Red "1.8 TFT SPI V1.1" boards differ. If colors, offset or rotation are
off, set these in a drop-in for `pi-radio.service`:
`LCD_BGR=1`, `LCD_INVERT=1`, `LCD_OFFSET_X=2`, `LCD_OFFSET_Y=1`,
`LCD_ROTATION=270`, `LCD_SPI_HZ=16000000`.

## Behaviour

- Left knob: volume (2 % a detent). Press: play/stop.
- Right knob: browse stations; the choice starts after 2.5 s or on press.
- mpd restores the last station at boot. If a stream drops, the controller
  restarts it with backoff (1 s up to 30 s) unless you pressed stop.
