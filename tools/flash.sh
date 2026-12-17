#!/usr/bin/env sh
# Build, flash and monitor the firmware: tools/flash.sh [seconds]
set -e
cd "$(dirname "$0")/.."
. ~/export-esp.sh
laze -C firmware build -b m5stickc-plus2
ELF=build/bin/m5stickc-plus2/cargo/xtensa-esp32-none-elf/release/firmware
PORT="${FLUIDPENDANT_PORT:-/dev/ttyACM0}"
espflash flash --port "$PORT" \
  --chip esp32 --flash-size 8mb --partition-table firmware/partitions.csv --non-interactive "$ELF"
exec tools/devctl.py "$ELF" --port "$PORT" --seconds "${1:-0}"
