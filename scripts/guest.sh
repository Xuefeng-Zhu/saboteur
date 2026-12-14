#!/bin/bash
# Saboteur guest helper. usage: scripts/guest.sh build|start|stop|ip|ssh <cmd>
# Env: GUEST_DIR (mkqnximage work dir, default /opt/qnx-vm/sab; must be writable by you),
#      QNX_SDP (default ~/qnx800), SSH_PUBKEY (default ~/.ssh/id_ed25519.pub, baked into the image for root).
# QEMU runs under TCG on the dev box (nested KVM hangs there).
set -e
export GUEST_DIR=${GUEST_DIR:-/opt/qnx-vm/sab}
QNX_SDP=${QNX_SDP:-$HOME/qnx800}
SSH_PUBKEY=${SSH_PUBKEY:-$HOME/.ssh/id_ed25519.pub}
REPO=$(cd "$(dirname "$0")/.." && pwd)
export PATH=$PATH:/usr/sbin:/sbin        # runimage needs brctl to pick virbr0
sdp(){ source "$QNX_SDP/qnxsdp-env.sh" >/dev/null; }
case "$1" in
 build)
   mkdir -p "$GUEST_DIR/local/snippets"
   for f in "$REPO"/guest/mkqnximage/snippets/*; do sed "s|@REPO@|$REPO|g" "$f" > "$GUEST_DIR/local/snippets/$(basename "$f")"; done
   sdp; cd "$GUEST_DIR"; mkqnximage --type=qemu --arch=x86_64 --ssh-ident="$SSH_PUBKEY" --hostname=saboteur --noprompt --build ;;
 start)
   sudo "$REPO/scripts/setup-virbr0.sh" >/dev/null   # idempotent; edit if you already have a virbr0 bridge
   mkdir -p "$REPO/logs"
   sdp; cd "$GUEST_DIR"; setsid nohup bash -c 'mkqnximage --run=-h' > "$REPO/logs/qemu-run.log" 2>&1 < /dev/null &
   sleep 2; grep 'QEMU Command' "$REPO/logs/qemu-run.log" || cat "$REPO/logs/qemu-run.log" ;;
 stop) sdp; cd "$GUEST_DIR"; mkqnximage --stop ;;
 ip) sdp; cd "$GUEST_DIR"; mkqnximage --getip ;;
 ssh) shift; IP=$("$0" ip); ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o ConnectTimeout=10 root@$IP "$@" ;;
 *) echo "usage: $0 build|start|stop|ip|ssh <cmd>"; exit 1;;
esac
