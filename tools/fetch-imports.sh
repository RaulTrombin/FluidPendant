#!/usr/bin/env sh
# Fetch the pinned Ariel OS checkout into build/imports/ariel-os, exactly
# where `laze` puts it. Cargo needs it for the firmware crate and for
# .cargo/config.toml, so run this once after cloning (laze does it too on the
# first `laze build`).
set -e
cd "$(dirname "$0")/.."
TAG=v0.6.0   # keep in sync with laze-project.yml
DEST=build/imports/ariel-os
if [ -d "$DEST/.git" ]; then
    echo "$DEST already present"
    exit 0
fi
mkdir -p build/imports
git clone --quiet --depth 1 --branch "$TAG" https://github.com/ariel-os/ariel-os "$DEST"
echo "fetched Ariel OS $TAG into $DEST"
