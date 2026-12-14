#!/bin/bash
# Saboteur long run: cycle seeded virtio-blk (devb-virtio) and virtio-i2c (Patchbay i2c-virtio) fault cases
# for at least DURATION seconds, one JSON per case, raw logs per case.
# usage: scripts/longrun.sh [DURATION_S=3700] [OUTDIR]
# Oracles per case: kernel = serial heartbeat (SAB KHB on /dev/ser1 -> qemu.out) advanced during the case
# AND ssh answers; driver crash = driver pid changed / gone without the harness restarting it;
# hang = a fault-phase guest op exceeded its timeout; silent corruption = SAB CORRUPT (data differs, status OK);
# recovery = benign write+verify after SET benign, else harness forced restart (timed on the host clock),
# else full cold reboot.
set -u
REPO=$(cd "$(dirname "$0")/.." && pwd); cd "$REPO"
MODE=run
case "${1:-}" in --one|--setup) MODE=$1; shift;; esac
DUR=${1:-3700}
OUT=${OUT:-results/longrun-$(date +%Y%m%d-%H%M)}; [ $MODE = run ] && [ -n "${2:-}" ] && OUT=$2
mkdir -p "$OUT"; export RESULTS=$OUT
QOUT=${GUEST_DIR:-/opt/qnx-vm/sab}/output/qemu.out
RUNLOG=$OUT/longrun.log
TAG=${TAG:-longrun}
export EVLOG=logs/events-i2c-$TAG.jsonl
BEV=logs/events-blk-$TAG.jsonl
say(){ echo "$(date '+%F %T %Z') $*" | tee -a "$RUNLOG"; }
sshg(){ timeout "${T:-60}" scripts/guest.sh ssh "$@"; }
ctl(){ python3 -c "import socket,sys; s=socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sys.argv[1]); s.sendall(sys.argv[2].encode()+b'\n'); print(s.recv(8192).decode().strip())" "$1" "$2"; }
ctlb(){ ctl /tmp/saboteur-ctl.sock "$1"; }
khb(){ grep -a 'SAB KHB' "$QOUT" 2>/dev/null | tail -1 | awk '{print $3}'; }
ms(){ date +%s%3N; }
REBOOTS=0

# NB: `pidin -p NAME` exits 0 even when nothing matches; test for a row after the header instead
start_devb(){ sshg 'pidin -p devb-virtio -f a | awk "NR>1{f=1} END{exit !f}" || { nohup devb-virtio virtio qsize=64 >>/tmp/devb.log 2>&1 & }; waitfor /dev/hd1 10 && echo HD1_OK' ; }
devb_pid(){ sshg 'pidin -p devb-virtio -f a | awk "NR>1{print \$1; exit}"' | tr -d ' \r'; }

guest_setup(){
  local IP; IP=$(scripts/guest.sh ip)
  scp -q -o BatchMode=yes -o StrictHostKeyChecking=no guest/sab_raw_io guest/sab_i2c_workload guest/sab_driver_supervisor.sh root@$IP:/tmp/ || return 1
  # devb-virtio is NOT started here: each cycle runs its i2c cases first, then starts devb-virtio
  # (a driver interaction observed on 2026-12-07 is under private triage).                                     
  sshg 'nohup sh -c "while :; do echo SAB KHB \$(date +%s); sleep 2; done > /dev/ser1" >/dev/null 2>&1 &
        pidin -p i2c-virtio -f a | awk "NR>1{f=1} END{exit !f}" || { i2c-virtio -t 1000 -v --u 1 </dev/null >>/tmp/i2cv.log 2>&1 & }; waitfor /dev/i2c1 5' || return 1
}

cold_boot(){
  REBOOTS=$((REBOOTS+1)); say "COLD BOOT #$REBOOTS ($1)"
  scripts/guest.sh stop >/dev/null 2>&1; sleep 3; pkill -f qemu-system-x86_64.*saboteur 2>/dev/null
  scripts/backends.sh start $TAG >/dev/null
  scripts/guest.sh start >/dev/null
  for i in $(seq 1 60); do T=15 sshg 'uname -a' >/dev/null 2>&1 && break; sleep 5; done
  guest_setup && say "boot ok" || { say "boot FAILED"; return 1; }
}

blk_case(){ # M S R
  local M=$1 S=$2 R=$3 id=$1-s$2
  local log=$OUT/guest-$id.log ev=$OUT/events-$id.jsonl j=$OUT/short-$id.json
  local k0 k1 pid0 pid1 pid2 rcv=0 rcw=0 rcr=-1 forced="" reboot=false t0 t1 ev0 st crash=false startfail=false
  : > "$log"
  ctlb "SET benign 0 0 0" >/dev/null
  start_devb >/dev/null
  # setup (benign): write the pattern, bounce the driver so later reads reach the device, not the cache
  T=60 sshg "/tmp/sab_raw_io write --dev /dev/hd1 --seed $S --sector 2048 --sectors 256 | grep -v HB" >> "$log" 2>&1
  T=30 sshg 'slay -9 devb-virtio; sleep 1' >/dev/null 2>&1; start_devb >/dev/null
  pid0=$(devb_pid); k0=$(khb); ev0=$(wc -l < $BEV)
  ctlb "SET $M $S $R 0" >/dev/null
  echo "=== fault phase mutator=$M seed=$S rate=$R pid=$pid0" >> "$log"
  case $M in cfg_*)
    # config-space lies are read at driver start: restart the driver under the mutator
    T=30 sshg 'slay -9 devb-virtio; sleep 1; nohup devb-virtio virtio qsize=64 >/tmp/devb.log 2>&1 & waitfor /dev/hd1 10 && echo HD1_OK || echo HD1_MISSING; sleep 1; cat /tmp/devb.log; ls -l /dev/hd1* 2>&1' >> "$log" 2>&1
    grep -q HD1_MISSING "$log" && startfail=true
    pid0=$(devb_pid) ;;
  esac
  timeout 45 scripts/guest.sh ssh "/tmp/sab_raw_io verify --dev /dev/hd1 --seed $S --sector 2048 --sectors 256" >> "$log" 2>&1; rcv=$?
  timeout 45 scripts/guest.sh ssh "/tmp/sab_raw_io write --dev /dev/hd1 --seed $((S+1)) --sector 8192 --sectors 128" >> "$log" 2>&1; rcw=$?
  st=$(ctlb STATS); echo "=== backend STATS (fault phase): $st" >> "$log"
  ctlb "SET benign 0 0 0" >/dev/null
  T=20 sshg 'slay -9 sab_raw_io 2>/dev/null; true' >/dev/null 2>&1
  pid1=$(devb_pid)
  [ -n "$pid0" ] && [ "$pid0" != "$pid1" ] && crash=true
  echo "=== after fault: driver_pid_before=$pid0 driver_pid_after=${pid1:-NONE}" >> "$log"
  # recovery: benign write+verify on a fresh region
  rec(){ timeout 40 scripts/guest.sh ssh "/tmp/sab_raw_io write --dev /dev/hd1 --seed $((S+2)) --sector 12288 --sectors 16 >/dev/null && /tmp/sab_raw_io verify --dev /dev/hd1 --seed $((S+2)) --sector 12288 --sectors 16 | grep -v HB" >> "$log" 2>&1; }
  echo "=== recovery check (benign)" >> "$log"
  rec; rcr=$?
  if [ $rcr -ne 0 ] || ! tail -3 "$log" | grep -q 'SAB ITER ok'; then
    echo "=== recovery failed rc=$rcr: harness forced driver restart" >> "$log"
    t0=$(ms)
    T=30 sshg 'slay -9 sab_raw_io devb-virtio 2>/dev/null; sleep 0.2; nohup devb-virtio virtio qsize=64 >>/tmp/devb.log 2>&1 & waitfor /dev/hd1 10' >> "$log" 2>&1
    rec; rcr=$?
    t1=$(ms)
    if [ $rcr -eq 0 ] && tail -3 "$log" | grep -q 'SAB ITER ok'; then forced=$((t1-t0)); echo "=== forced restart + benign I/O ok in ${forced} ms (host clock)" >> "$log"
    else echo "=== forced restart did not recover" >> "$log"; reboot=true; fi
  fi
  k1=$(khb)
  local sshok=false; T=20 sshg 'uname -a' >> "$log" 2>&1 && sshok=true
  tail -n +$((ev0+1)) $BEV > "$ev"
  python3 - "$log" "$ev" "$j" "$M" "$S" "$R" "$rcv" "$rcw" "${k0:-0}" "${k1:-0}" "$sshok" "$crash" "${forced}" "$reboot" "$startfail" "$pid0" "$pid1" <<'PY'
import json,sys
log,ev,j,M,S,R,rcv,rcw,k0,k1,sshok,crash,forced,reboot,startfail,pid0,pid1=sys.argv[1:]
t=open(log,errors='replace').read(); fault=t.split('=== backend STATS')[0].split('=== fault phase',1)[-1]
rec=t.split('=== recovery check',1)[-1]
d={"device":"virtio-blk","driver":"devb-virtio","mutator":M,"seed":int(S),"rate":float(R),
 "verify_rc":int(rcv),"write_rc":int(rcw),"hang":int(rcv)==124 or int(rcw)==124,
 "silent_corruptions":fault.count('SAB CORRUPT'),"io_errors":fault.count('SAB IOERR'),
 "driver_start_failed_under_fault":startfail=='true',
 "driver_alive":crash!='true',"driver_downs":1 if crash=='true' else 0,"driver_pid_before":pid0 or None,"driver_pid_after":pid1 or None,
 "restart_ms_samples":[], "forced_restart_ms":int(forced) if forced else None,
 "recovered_benign_iter_ok":('SAB ITER ok' in rec) and reboot!='true',"needed_reboot":reboot=='true',
 "kernel_serial_hb":[int(k0),int(k1)],"kernel_alive":(int(k1)>int(k0)) and sshok=='true',
 "mutations_logged":sum(1 for _ in open(ev)),
 "guest_log":log,"events":ev,
 "replay":f"scripts/longrun.sh --one blk {M} {S} {R}"}
json.dump(d,open(j,'w')); print(json.dumps({k:d[k] for k in ("mutator","seed","hang","silent_corruptions","io_errors","driver_alive","forced_restart_ms","recovered_benign_iter_ok","kernel_alive")}))
PY
  $reboot && cold_boot "blk $id did not recover"
}

i2c_case(){ # M S R
  local M=$1 S=$2 R=$3 k0 k1 j=$OUT/short-i2c-$1-s$2.json
  k0=$(khb)
  scripts/i2c-session.sh $M $S $R 2 240 > /dev/null 2>&1
  k1=$(khb)
  python3 - "$j" "${k0:-0}" "${k1:-0}" "$M" "$S" "$R" <<'PY'
import json,sys
j,k0,k1,M,S,R=sys.argv[1:]
try: d=json.load(open(j))
except Exception as e: d={"device":"virtio-i2c","driver":"Patchbay i2c-virtio","mutator":M,"seed":int(S),"rate":float(R),"harness_error":str(e)}
d["kernel_serial_hb"]=[int(k0),int(k1)]
d["kernel_alive"]=bool(d.get("kernel_alive")) and int(k1)>int(k0)
d["replay"]=f"scripts/longrun.sh --one i2c {M} {S} {R}"
json.dump(d,open(j,'w')); print(json.dumps({k:d.get(k) for k in ("mutator","seed","hang","silent_corruptions","io_errors","driver_alive","recovered_benign_iter_ok","kernel_alive")}))
PY
}

# ---- case table: (device mutator rate). Seeds = 1000*cycle + index.
BLK="used_idx_fwd:0.2 used_idx_back:0.2 used_len_huge:0.2 used_len_zero:0.2 used_id_oob:0.2 used_id_dup:0.2 bad_status:0.2 irq_storm:0.3 irq_none:0.3 hang:0.15 silent_corrupt:0.3 wrong_completion:0.2 needs_reset:0.1"
# cfg_capacity_* not cycled: a dry run showed guest I/O unaffected after a driver restart under the mutator
# (QEMU appears to cache vhost-user-blk config at connect; unverified). They need a cold boot per case.
# irq_storm last: in a dry run it left i2c-virtio completing every op only at its 1 s deadline until reboot
I2C="hang:0.05 used_id_oob:0.1 bad_status:0.1 used_len_zero:0.1 used_len_huge:0.1 used_idx_fwd:0.1 used_idx_back:0.1 used_id_dup:0.1 silent_corrupt:0.2 needs_reset:0.02 irq_none:0.2 irq_storm:0.2"

# replay one case on an already booted guest: [OUT=dir TAG=backend-tag] scripts/longrun.sh --one blk|i2c MUTATOR SEED RATE
if [ $MODE = --one ]; then dev=$1; m=$2; s=$3; r=$4; ${dev}_case $m $s $r; exit; fi
if [ $MODE = --setup ]; then guest_setup && echo SETUP_OK; exit; fi

SEED0=${SEED0:-0}   # seed = SEED0 + cycle*1000 + case index, so separate runs never reuse seeds
# host-clock watchdog: the dev box can be suspended while idle; log any wall-clock gap > 30 s so frozen
# time is visible and can be excluded from the active duration
( p=$(date +%s); while sleep 5; do n=$(date +%s); [ $((n-p)) -gt 30 ] && say "HOST FREEZE gap=$((n-p))s"; p=$n; done ) &
WD=$!; trap 'kill $WD 2>/dev/null' EXIT
say "longrun start dur=${DUR}s out=$OUT seed0=$SEED0"
cold_boot "initial" || { say "initial boot failed"; exit 1; }
START=$(date +%s); cycle=0
while [ $(( $(date +%s) - START )) -lt $DUR ]; do
  cycle=$((cycle+1)); idx=0
  [ $cycle -gt 1 ] && { cold_boot "cycle $cycle: fresh boot so i2c runs before devb-virtio" || break; }
  for phase in i2c blk; do
    [ $phase = i2c ] && list=$I2C || list=$BLK
    for spec in $list; do
      [ $(( $(date +%s) - START )) -ge $DUR ] && break 2
      idx=$((idx+1)); m=${spec%%:*}; r=${spec##*:}; s=$((SEED0+cycle*1000+idx)); dev=$phase
      pgrep -f "saboteur --socket /tmp/saboteur-blk.sock" >/dev/null && pgrep -f "saboteur --device i2c" >/dev/null || cold_boot "backend process gone before $dev $m s$s"
      T=20 sshg true >/dev/null 2>&1 || cold_boot "ssh dead before $dev $m s$s"
      say "case $dev $m s$s r$r: $(${dev}_case $m $s $r 2>>$RUNLOG | tail -1)"
    done
  done
  say "cycle $cycle done"
done
say "longrun end elapsed=$(( $(date +%s) - START ))s cycles=$cycle reboots=$REBOOTS"
