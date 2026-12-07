#!/bin/bash
# Saboteur guest helper. usage: scripts/guest.sh build|start|stop|ip|ssh <cmd>
# Guest dir lives on the big / disk; QEMU runs under TCG on this box (nested KVM hangs).
set -e
GUEST_DIR=${GUEST_DIR:-/opt/qnx-vm/sab}
REPO=$(cd "$(dirname "$0")/.." && pwd)
export PATH=$PATH:/usr/sbin:/sbin        # runimage needs brctl to pick virbr0
sdp(){ source ~/qnx800/qnxsdp-env.sh >/dev/null; }
case "$1" in
 build)
   mkdir -p "$GUEST_DIR/local/snippets"; cp "$REPO"/guest/mkqnximage/snippets/* "$GUEST_DIR/local/snippets/"
   sdp; cd "$GUEST_DIR"; mkqnximage --type=qemu --arch=x86_64 --ssh-ident=$HOME/.ssh/id_ed25519.pub --hostname=saboteur --noprompt --build ;;
 start)
   sudo /workspace/qnx-hackathon/setup-virbr0.sh >/dev/null
   sdp; cd "$GUEST_DIR"; setsid nohup bash -c 'mkqnximage --run=-h' > "$REPO/logs/qemu-run.log" 2>&1 < /dev/null &
   sleep 2; grep 'QEMU Command' "$REPO/logs/qemu-run.log" || cat "$REPO/logs/qemu-run.log" ;;
 stop) sdp; cd "$GUEST_DIR"; mkqnximage --stop ;;
 ip) sdp; cd "$GUEST_DIR"; mkqnximage --getip ;;
 ssh) shift; IP=$("$0" ip); ssh -o BatchMode=yes -o StrictHostKeyChecking=no -o ConnectTimeout=10 root@$IP "$@" ;;
 *) echo "usage: $0 build|start|stop|ip|ssh <cmd>"; exit 1;;
esac
