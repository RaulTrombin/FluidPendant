#!/usr/bin/env sh
# One-time host setup. Xtensa Rust is pinned to 1.95.0.0 (the version Ariel OS
# v0.6.0 CI uses). 1.100.0.0 (espup default in Dec 2026) builds firmware that
# hangs at boot on this chip — see docs/adr/0001.
set -e
cargo install --locked espup laze espflash defmt-print
espup install -t esp32 -v 1.95.0.0
python3 -c "import serial" || pip install --user pyserial
python3 -c "import PIL" || pip install --user pillow   # devctl screenshots
