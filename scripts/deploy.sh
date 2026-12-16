#!/bin/bash
# Build for the Pi and install the controller:  scripts/deploy.sh [host]
set -euo pipefail
host="${1:-pi-radio.local}"
root="$(cd "$(dirname "$0")/.." && pwd)"
t=aarch64-unknown-linux-gnu
"$root/scripts/cargo.sh" build --release --target $t
scp "$root/target/$t/release/pi-radio" "$host:/tmp/pi-radio"
ssh "$host" 'sudo install -m755 /tmp/pi-radio /usr/local/bin/pi-radio && sudo systemctl restart pi-radio && systemctl --no-pager -n 5 status pi-radio | tail -n 5'
