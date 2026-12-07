#!/bin/bash
# End-to-end silent_corrupt via raw /dev/hd1 with driver-bounce cache bypass.
set -e
REPO=$(cd "$(dirname "$0")/.." && pwd)
cd "$REPO"
SEED=${1:-42}
SECTOR=${2:-2048}
SECTORS=${3:-64}
ctl(){ python3 -c "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect('/tmp/saboteur-ctl.sock'); s.sendall(sys.argv[1].encode()+b'\n'); print(s.recv(8192).decode())" "$1"; }
sshg(){ scripts/guest.sh ssh "$@"; }
mkdir -p logs results
GUEST_LOG=logs/blk-raw-check-s${SEED}.log
: > "$GUEST_LOG"
ctl "SET benign 0 0 0"
sshg "/tmp/sab_raw_io write --dev /dev/hd1 --seed $SEED --sector $SECTOR --sectors $SECTORS" | tee -a "$GUEST_LOG"
sshg 'kill -9 $(pidin -p devb-virtio | awk "NR>1{print \$1; exit}"); sleep 1; nohup /system/bin/devb-virtio virtio qsize=64 >/tmp/devb.log 2>&1 & sleep 4; ls /dev/hd1' | tee -a "$GUEST_LOG"
ctl "SET silent_corrupt $SEED 1.0 0"
sshg "/tmp/sab_raw_io verify --dev /dev/hd1 --seed $SEED --sector $SECTOR --sectors $SECTORS" | tee -a "$GUEST_LOG"
ctl STATS | tee -a "$GUEST_LOG"
scripts/oracle.sh summarize "$GUEST_LOG" /dev/null | tee "results/blk-raw-check-s${SEED}.json"
