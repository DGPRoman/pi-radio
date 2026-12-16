#!/bin/bash
# Copy provision/ to the Pi and run setup.sh there:  scripts/provision.sh [host]
set -euo pipefail
host="${1:-pi-radio.local}"
root="$(cd "$(dirname "$0")/.." && pwd)"
rsync -a --delete "$root/provision/" "$host:pi-radio-provision/"
ssh -t "$host" 'sudo ~/pi-radio-provision/setup.sh'
