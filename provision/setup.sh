#!/bin/bash
# One-time (idempotent) setup of a fresh Raspberry Pi OS Lite for pi-radio.
# Run on the Pi from the repo's provision dir:  sudo ./setup.sh
set -euo pipefail
cd "$(dirname "$0")/files"
[ "$(id -u)" = 0 ] || { echo "run with sudo" >&2; exit 1; }

echo "== packages"
apt-get update
DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    mpd mpc alsa-utils iw dnsmasq-base   # dnsmasq-base: DHCP for the setup hotspot

echo "== trim services"
touch /etc/cloud/cloud-init.disabled
for u in ModemManager bluetooth hciuart triggerhappy \
         dphys-swapfile apt-daily.timer apt-daily-upgrade.timer man-db.timer \
         e2scrub_reap NetworkManager-wait-online rpi-eeprom-update; do
    systemctl disable --now "$u" 2>/dev/null || true
done
swapoff -a || true

echo "== logs in RAM"
install -D -m644 journald.conf /etc/systemd/journald.conf.d/pi-radio.conf

echo "== Wi-Fi power save off"
install -D -m644 wifi-powersave.conf /etc/NetworkManager/conf.d/wifi-powersave.conf
install -m644 wifi-powersave-off.service /etc/systemd/system/
systemctl enable wifi-powersave-off.service

echo "== audio"
install -m644 asound.conf /etc/asound.conf
install -m644 mpd.conf /etc/mpd.conf
install -D -m644 mpd-override.conf /etc/systemd/system/mpd.service.d/pi-radio.conf
install -d -o mpd -g audio /var/lib/mpd/music /var/lib/mpd/playlists
# The settings page edits the list as user radio (group audio). Keep an
# existing list: it may hold stations added from the phone.
chmod 2775 /var/lib/mpd/playlists
[ -e /var/lib/mpd/playlists/stations.m3u ] ||
    install -m664 -o mpd -g audio stations.m3u /var/lib/mpd/playlists/stations.m3u
chmod g+w /var/lib/mpd/playlists/stations.m3u
# Debian enables mpd.socket along with mpd.service ("Also="), and socket
# activation would start mpd only on first connect. Mask it: mpd starts at boot.
systemctl enable mpd.service
systemctl disable --now mpd.socket 2>/dev/null || true
systemctl mask mpd.socket
systemctl daemon-reload
systemctl restart mpd.service

echo "== radio user + controller unit"
id radio >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin radio
usermod -aG gpio,spi,input,audio radio
install -m644 pi-radio.service /etc/systemd/system/
# Wi-Fi page and setup network: let user radio drive NetworkManager.
install -D -m644 pi-radio-network.rules /etc/polkit-1/rules.d/50-pi-radio.rules
systemctl daemon-reload
systemctl enable pi-radio.service   # starts once the binary is deployed

echo "== first queue: all stations, repeat current stream on drop"
for i in $(seq 1 30); do mpc -q status >/dev/null 2>&1 && break; sleep 1; done
if [ -z "$(mpc playlist)" ]; then
    mpc -q load stations
    mpc -q repeat on
    mpc -q single on
    mpc -q volume 40
fi
echo "done. aplay -l should list MAX98357A; reboot recommended."
