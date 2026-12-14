#!/bin/bash
# Fetch and build the third-party QNX virtio-i2c driver Saboteur tests (Patchbay, MIT licence).
set -e
REPO=$(cd "$(dirname "$0")/.." && pwd)
REV=bd2ffcde15566f57b90fd17ad4c24a56d8cb8100
D="$REPO/third_party/Patchbay"
[ -d "$D/.git" ] || git clone https://github.com/Marc-Dvci/Patchbay "$D"
git -C "$D" checkout -q "$REV"
source "${QNX_SDP:-$HOME/qnx800}/qnxsdp-env.sh" >/dev/null
make -C "$D/driver" ARCH=x86_64
ls -la "$D/driver/build/x86_64/i2c-virtio" "$D/driver/build/x86_64/pbprobe"
