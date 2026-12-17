# Setting up pi-radio from scratch

Step by step, from a blank SD card to a playing radio. Everything runs from a
Linux desktop and over SSH to the Pi.

On the desktop you need `rpi-imager`, `docker`, `ssh`, `rsync` and an SSH key
(`~/.ssh/id_ed25519.pub` or `id_rsa.pub`). Rust is not needed on the host:
builds run in Docker.

The examples use the user `pi` and the hostname `pi-radio`. Change them in
step 2 if you like, and use your own in the commands below.

## 1. Write the OS to the SD card

1. Insert the card and start `rpi-imager`.
2. Device: **Raspberry Pi Zero 2 W**.
3. OS: Raspberry Pi OS (other) → **Raspberry Pi OS Lite (64-bit)** (Trixie, no desktop).
4. Storage: the SD card. Check the size so you do not pick a system disk.
5. Skip "OS customisation". Older Imager releases (1.8.x) do not apply it to
   Trixie images, which configure the first boot with cloud-init. Step 2 does
   it by hand instead, which works with any Imager.
6. Write, and wait for the verification.

## 2. Configure the card before the first boot

Remove and re-insert the card so the `bootfs` partition is mounted (usually
`/run/media/$USER/bootfs`). The templates are in `provision/boot/`:

```bash
B=/run/media/$USER/bootfs
cp provision/boot/user-data.example      $B/user-data
cp provision/boot/network-config.example $B/network-config
cat provision/boot/config.txt.append >> $B/config.txt
```

Then edit:

- `$B/user-data`: user name and your public key (`cat ~/.ssh/id_ed25519.pub`).
  The account has no password: key login only, passwordless sudo.
- `$B/network-config`: Wi-Fi name and password, country code. **2.4 GHz
  only**: the Zero 2 W cannot see 5 GHz networks.
- `$B/config.txt`: the `# --- pi-radio ---` block is now at the end. Also,
  higher up in the file:
  - `#dtparam=spi=on` → `dtparam=spi=on` (display);
  - `dtparam=audio=on` → `dtparam=audio=off` (no on-board audio);
  - optionally `camera_auto_detect=0` and `display_auto_detect=0`.

Check the YAML:

```bash
python3 -c "import yaml; [yaml.safe_load(open('$B/' + f)) for f in ('user-data', 'network-config')]; print('ok')"
```

Eject the card.

## 3. First boot

Put the card in the Pi and power it. The first boot runs cloud-init and takes
1–3 minutes. Then:

```bash
ssh pi@pi-radio.local
aplay -l     # expect: card 0: MAX98357A
```

If `pi-radio.local` does not resolve, find the Pi's IP in the router, or run
`ip neigh` on the desktop: Raspberry Pi MAC addresses start with `b8:27:eb`,
`d8:3a:dd`, `dc:a6:32`, `e4:5f:01` or `2c:cf:67`.

## 4. Provision the system (mpd, audio, services)

From the repo root on the desktop:

```bash
scripts/provision.sh pi@pi-radio.local
```

It copies `provision/` to the Pi and runs `setup.sh` there. Safe to re-run.
It takes ~10 minutes the first time (mpd pulls ~180 packages):

- installs `mpd`, `mpc`, `alsa-utils`, `iw`;
- disables cloud-init (its job is done), Bluetooth, ModemManager, the swap
  file and apt timers (Trixie keeps its zram swap, which does not wear the SD);
- keeps the journal in RAM;
- turns Wi-Fi power save off (NetworkManager and the `wifi-powersave-off` unit);
- `/etc/asound.conf`: ALSA `default` goes through dmix at 48 kHz to the MAX98357A;
- `/etc/mpd.conf`: local socket and 127.0.0.1 only, runs as `mpd`, resumes
  the last station at boot; `mpd.socket` is masked so mpd starts at boot;
- copies `provision/files/stations.m3u` to `/var/lib/mpd/playlists/`, loads
  it, sets repeat + single so a dropped stream is retried;
- creates the `radio` user and the `pi-radio` service (it starts once the
  binary is installed).

Then `ssh pi@pi-radio.local sudo reboot`. Check: `mpc play 1; mpc status`.

## 5. Install the controller

```bash
scripts/deploy.sh pi@pi-radio.local
```

Cross-builds in Docker, installs `/usr/local/bin/pi-radio`, restarts the
service. Logs: `journalctl -u pi-radio -f`. Without display or encoders it
runs headless and logs `0 input devices`.

## 6. Telegram bot (separate repo, `pi-bot`)

See that repo's README: create the bot with @BotFather, put the token in
`/etc/pi-bot.env` on the Pi, then run its `scripts/deploy.sh`.

## 7. Wiring

![Wiring diagram](wiring.svg)

| Part | Pi pin (BCM) |
|---|---|
| MAX98357A | BCLK 18, LRC 19, DIN 21, VIN 5 V, GND |
| ST7735S display | SCK 11, SDA 10, CS 8, A0 24, RESET 25, LED 3.3 V, VCC 5 V (or 3.3 V with jumper J1 closed), GND |
| Left encoder (volume) | CLK 17, DT 27, SW 22, + **3.3 V**, GND |
| Right encoder (stations) | CLK 5, DT 6, SW 26, + **3.3 V**, GND |

HW-040 encoders must get 3.3 V, not 5 V: their pull-ups go to `+`, and 5 V on
a GPIO damages the Pi.

To keep amp noise down when the Pi and the amp share one 5 V supply: run
separate 5 V/GND wire pairs from one terminal block to the Pi and to the amp
(star ground), and put a 10 µH choke with 1000 µF next to the amp.

## 8. Enable the encoders

Once wired, uncomment the four encoder lines at the end of
`/boot/firmware/config.txt` and reboot. The left button sends `KEY_MENU`
(139), the right one `KEY_ENTER` (28). Check:

```bash
sudo apt install evtest && sudo evtest   # turn a knob: REL_X (left) / REL_Y (right)
```

If one detent gives two steps (or none), change `steps-per-period` (1, 2 or 4).

## 9. Display tuning

A strip of noise along one edge means the panel offset is wrong. The default
`LCD_OFFSET_X=4` fits the tested board; try 0, 2 or 4 (`LCD_OFFSET_Y`: 0..2
for the other axis). If colours are swapped, inverted, shifted or rotated,
create `/etc/default/pi-radio`:

```
LCD_BGR=1
LCD_INVERT=0
LCD_OFFSET_X=4
LCD_OFFSET_Y=0
LCD_ROTATION=90
```

and `sudo systemctl restart pi-radio`.

## Useful commands on the Pi

```bash
mpc status                   # what is playing
mpc play 2 / mpc stop
mpc volume 40
journalctl -b -u mpd -u pi-radio
systemd-analyze blame        # what slows the boot
```

## Settings page (phone)

Hold the left knob for 1.5 s. The screen shows an address (e.g.
`http://192.168.50.71/`) and a QR code: open it on a phone on the same Wi-Fi.
Pages: Stations, Wi-Fi, Location (weather on the clock), Colors. "Done", a
long press, or 10 minutes without requests closes it, and the web server stops.

What makes it work (all installed by `scripts/provision.sh`):

- `pi-radio.service`: `AmbientCapabilities=CAP_NET_BIND_SERVICE` for port 80,
  `StateDirectory=pi-radio` (`/var/lib/pi-radio/settings.json`),
  `ReadWritePaths=/var/lib/mpd/playlists`.
- `/var/lib/mpd/playlists` is `mpd:audio`, mode 2775; user `radio` is in
  `audio`, so it can rewrite `stations.m3u`.
- `/etc/polkit-1/rules.d/50-pi-radio.rules` lets user `radio` scan, save and
  forget Wi-Fi networks and start a hotspot through NetworkManager.

No Wi-Fi: if the radio is on no network when settings open, it starts its own,
`pi-radio-setup`, with a new 8-digit password shown on the screen. Join it,
open `http://10.42.0.1/`, pick your network. The radio leaves the setup
network and joins yours; if that fails, hold the knob again.

Check from a shell (port override for tests: `PI_RADIO_HTTP_PORT` in
`/etc/default/pi-radio`):

```bash
nmcli -t -f NAME,TYPE connection show         # saved networks
journalctl -u pi-radio -f                     # web/wifi/weather log lines
cat /var/lib/pi-radio/settings.json
```

## Edit the stations

Easiest: the settings page above. By hand: edit
`/var/lib/mpd/playlists/stations.m3u` on the Pi (`#EXTINF:-1,Name`, then the
URL), then `mpc clear && mpc load stations`. A station that sends titles
in Windows-1251 shows them as `?`: append `#charset=cp1251` to its URL
(mpd converts them then). `provision/files/stations.m3u` is
only the first list: provisioning does not overwrite an existing one.
