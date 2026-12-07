#!/bin/bash
# Short seeded virtio-i2c robustness session against Patchbay's i2c-virtio in a running QNX guest.
# Assumes: cold boot with scripts/backends.sh started BEFORE qemu; guest has /tmp/sab_i2c_workload and
# /tmp/sab_driver_supervisor.sh (scp'd). usage: scripts/i2c-session.sh MUTATOR SEED [RATE] [ITERS] [TIMEOUT_S]
set -u
REPO=$(cd "$(dirname "$0")/.." && pwd); cd "$REPO"
M=${1:?mutator}; S=${2:-0}; R=${3:-0.1}; ITERS=${4:-5}; TMO=${5:-120}
TAG=i2c-$M-s$S; EVLOG=${EVLOG:-logs/events-i2c-i2c-benign.jsonl}
RES=${RESULTS:-results}; mkdir -p "$RES"
OUT=$RES/guest-$TAG.log; EV=$RES/events-$TAG.jsonl
sshg(){ timeout 60 scripts/guest.sh ssh "$@"; }
ctl(){ python3 -c "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect('/tmp/saboteur-i2c-ctl.sock'); s.sendall(sys.argv[1].encode()+b'\n'); print(s.recv(8192).decode().strip())" "$1"; }
# summarize GUEST_LOG EVENTS M S R ITERS: fault-phase counts come from lines before "=== host".
summarize(){
  local out=$1 ev=$2 F; F=$(sed '/^=== host/q' "$out")
  local rc; rc=$(sed -n 's/^=== host: workload_rc=\([0-9]*\).*/\1/p' "$out")
  local hb ok bad cor ioe down rec alive drv rs muts resets
  hb=$(grep -c 'SAB HB' <<<"$F"); ok=$(grep -c 'SAB ITER ok' <<<"$F"); bad=$(grep -c 'SAB ITER bad' <<<"$F")
  cor=$(grep -c 'SAB CORRUPT' <<<"$F"); ioe=$(grep -c 'SAB IOERR' <<<"$F")
  down=$(grep -c 'driver_down' "$out"); rs=$(sed -n 's/.*restart_ms=\([0-9]*\).*/\1/p' "$out" | paste -sd, -)
  # authoritative crash oracle: the driver pid before vs after the fault phase
  local pb pa spur=0; pb=$(sed -n 's/^driver_pid_before=\([0-9]*\).*/\1/p' "$out")
  pa=$(sed -n '/^driver_pid_before=/,/^--- supervisor/p' "$out" | awk '$2 ~ /i2c-virtio$/ {print $1; exit}')
  if [ -n "$pb" ] && [ "$pb" = "$pa" ] && [ "$down" -gt 0 ]; then spur=$down; down=0; rs=""; fi
  resets=$(grep -c 'device reset (' "$out")
  rec=$(sed -n '/recovery check/,$p' "$out" | grep -c 'SAB ITER ok')
  alive=$(grep -q 'QNX saboteur 8.0.0' "$out" && echo true || echo false)
  drv=$(grep -q DRIVER_DEAD "$out" && echo false || echo true)
  muts=$(wc -l < "$ev")
  # guest-clock op latency: fault phase and benign recovery iteration (p50 > 500 ms = ops only finish at the
  # driver deadline, i.e. completions are found by its timeout re-read, not by an interrupt)
  local lf lr; lf=$(grep -m1 'SAB LAT' <<<"$F" | sed -n 's/.*p50_ms=\([0-9.]*\).*/\1/p')
  lr=$(sed -n '/recovery check/,$p' "$out" | grep -m1 'SAB LAT' | sed -n 's/.*p50_ms=\([0-9.]*\).*/\1/p')
  local deg; deg=$(python3 -c "import sys; print('true' if sys.argv[1] and float(sys.argv[1])>500 else 'false')" "${lr:-}")
  cat <<J
{"device":"virtio-i2c","driver":"Patchbay i2c-virtio","mutator":"$3","seed":$4,"rate":$5,"iters":$6,
 "workload_rc":${rc:-null},"hang":$([ "${rc:-0}" = 124 ] && echo true || echo false),"heartbeats":$hb,"iters_ok":$ok,"iters_bad":$bad,
 "silent_corruptions":$cor,"io_errors":$ioe,"driver_timeout_resets_logged":$resets,"driver_downs":$down,"supervisor_spurious_downs":$spur,"driver_pid_before":${pb:-null},"driver_pid_after":${pa:-null},"restart_ms_samples":[$rs],
 "mutations_logged":$muts,"p50_ms_fault":${lf:-null},"p50_ms_recovery":${lr:-null},"degraded_after_recovery":$deg,"kernel_alive":$alive,"driver_alive":$drv,"recovered_benign_iter_ok":$([ $rec -ge 1 ] && echo true || echo false),
 "guest_log":"$out","events":"$ev","replay":"scripts/i2c-session.sh $3 $4 $5 $6"}
J
}
if [ "$M" = "--summarize" ]; then shift; m=$1 s=$2 r=$3 it=$4; summarize ${RESULTS:-results}/guest-i2c-$m-s$s.log ${RESULTS:-results}/events-i2c-$m-s$s.jsonl $m $s $r $it; exit; fi
evstart=$(wc -l < $EVLOG 2>/dev/null || echo 0)
ctl "SET benign 0 0 0" >/dev/null
# make sure the driver runs, start the supervisor fresh
sshg 'pidin -p i2c-virtio -f a | awk "NR>1{f=1} END{exit !f}" || (i2c-virtio -t 1000 -v --u 1 </dev/null >>/tmp/i2cv.log 2>&1 &); waitfor /dev/i2c1 5;
  for p in $(pidin -f aA | awk "/sab_driver_supervisor/ && !/awk/{print \$1}"); do kill $p; done; sleep 1; : > /tmp/i2cv.log
  DRIVER=i2c-virtio RELAUNCH="i2c-virtio -t 1000 -v --u 1 </dev/null >>/tmp/i2cv.log 2>&1" WAITPATH=/dev/i2c1 \
  nohup /tmp/sab_driver_supervisor.sh >/tmp/sup.log 2>&1 &
  sleep 1; pidin -p i2c-virtio -f an' > /dev/null
PID0=$(sshg 'pidin -p i2c-virtio -f a | awk "NR>1{print \$1; exit}"' | tr -d ' ')
ctl "SET $M $S $R 0"
t0=$(date +%s.%N)
timeout $TMO scripts/guest.sh ssh "/tmp/sab_i2c_workload --iters $ITERS --blocks 16 --seed $S --hb-ms 500" > "$OUT" 2>&1
rc=$?
t1=$(date +%s.%N)
STATS=$(ctl STATS)
ctl "SET benign 0 0 0" >/dev/null
{
  echo "=== host: workload_rc=$rc wall_s=$(python3 -c "print(round($t1-$t0,2))") mutator=$M seed=$S rate=$R iters=$ITERS"
  echo "=== backend STATS (fault phase): $STATS"
  echo "=== guest after fault phase:"
  sshg "uname -a; echo supervisors_running=\$(pidin -f aA | grep -c [s]ab_driver_supervisor); echo driver_pid_before=$PID0; pidin -p i2c-virtio -f an | awk \"NR>1{f=1} {print} END{exit !f}\" || echo DRIVER_DEAD; echo '--- supervisor'; cat /tmp/sup.log; echo '--- i2c-virtio log'; cat /tmp/i2cv.log"
  echo "=== recovery check (benign, 1 iter):"
  sshg "/tmp/sab_i2c_workload --iters 1 --blocks 16 --seed 1000 --hb-ms 500" | grep -v 'SAB HB'
} >> "$OUT" 2>&1
grep '"dev":"i2c"' $EVLOG | tail -n +$((evstart+1)) > "$EV"
summarize "$OUT" "$EV" "$M" "$S" "$R" "$ITERS" > $RES/short-$TAG.json
cat $RES/short-$TAG.json
