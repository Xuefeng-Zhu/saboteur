#!/bin/bash
# Short seeded fault session. Assumes QNX guest already up with /dev/hd1 from a
# cold boot where saboteur was listening BEFORE qemu started (reconnect after
# backend restart is flaky; prefer scripts/guest.sh stop/start around backend).
# Flow: ensure benign -> mkfs/mount -> SET mutator -> run workload.
set -e
REPO=$(cd "$(dirname "$0")/.." && pwd)
cd "$REPO"
MUTATOR=${1:-hang}
SEED=${2:-99}
RATE=${3:-1.0}
AFTER=${4:-0}
ITERS=${5:-1}
BLOCKS=${6:-32}
mkdir -p logs results
GUEST_LOG=logs/guest-${MUTATOR}-s${SEED}.log
: > "$GUEST_LOG"
sshg(){ scripts/guest.sh ssh "$@"; }
ctl(){ python3 -c "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect('/tmp/saboteur-ctl.sock'); s.sendall(sys.argv[1].encode()+b'\n'); print(s.recv(8192).decode())" "$1"; }

ctl "SET benign 0 0 0"
sshg 'kill -9 $(pidin | awk "/sab_workload/{print \$1}") 2>/dev/null || true; umount /sab 2>/dev/null || true'
sshg 'mkqnx6fs -q /dev/hd1; mkdir -p /sab || true; mount -t qnx6 /dev/hd1 /sab; df -h /sab'
sshg 'test -x /tmp/sab_workload || echo "scp guest/sab_workload to /tmp first"'
ctl "SET $MUTATOR $SEED $RATE $AFTER"
ctl STATS
sshg 'rm -f /tmp/supervisor.log; nohup /tmp/sab_supervisor.sh >/tmp/supervisor.log 2>&1 &'
set +e
timeout 60 sshg "/tmp/sab_workload --path /sab/pat --blocks $BLOCKS --iters $ITERS --seed $SEED --fsync --hb-ms 500" > "$GUEST_LOG" 2>&1
rc=$?
set -e
{
  echo "workload_rc=$rc"
  sshg 'pidin -p devb-virtio arg || echo DRIVER_DEAD; pidin | grep sab_workload || true; uname -a; cat /tmp/supervisor.log 2>/dev/null || true'
  ctl STATS
} >> "$GUEST_LOG" 2>&1
sshg 'kill -9 $(pidin | awk "/sab_workload/{print \$1}") 2>/dev/null || true' || true
scripts/oracle.sh summarize "$GUEST_LOG" /dev/null | tee "results/short-${MUTATOR}-s${SEED}.json" || true
echo "see $GUEST_LOG"
