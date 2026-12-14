#!/bin/bash
# Saboteur demo: one short end-to-end session against Patchbay's QNX i2c-virtio driver.
# cold boot (backends listening first) -> benign check -> two seeded fault cases -> recovery -> report.
# usage: scripts/demo.sh [OUTDIR]     (env: QNX_SDP default ~/qnx800, GUEST_DIR default /opt/qnx-vm/sab; builds the guest image if missing)
set -eu
export PATH="$HOME/.cargo/bin:$PATH"   # Rust stable via rustup (the distro rustc is too old for the locked crates)
REPO=$(cd "$(dirname "$0")/.." && pwd); cd "$REPO"
export QNX_SDP=${QNX_SDP:-$HOME/qnx800} GUEST_DIR=${GUEST_DIR:-/opt/qnx-vm/sab}
OUT=${1:-results/demo-$(date +%Y%m%d-%H%M%S)}
export RESULTS=$OUT TAG=demo EVLOG=logs/events-i2c-demo.jsonl
mkdir -p "$OUT" logs
step(){ printf '\n\033[1m== %s\033[0m\n' "$*"; }

step "1/6 build host backend and guest workload"
(cd host && cargo build --release -q)
[ -x guest/sab_i2c_workload ] || { source "$QNX_SDP/qnxsdp-env.sh" >/dev/null; qcc -Vgcc_ntox86_64 -O2 -o guest/sab_i2c_workload guest/sab_i2c_workload.c; }
[ -x guest/sab_raw_io ] || { source "$QNX_SDP/qnxsdp-env.sh" >/dev/null; qcc -Vgcc_ntox86_64 -O2 -o guest/sab_raw_io guest/sab_raw_io.c; }
[ -f "$GUEST_DIR/output/ifs.bin" ] || scripts/guest.sh build

step "2/6 cold boot: backends listen first, then QEMU (TCG) boots QNX 8.0"
scripts/guest.sh stop >/dev/null 2>&1 || true; sleep 2
scripts/backends.sh start demo
scripts/guest.sh start | grep -o 'vhost-user-[a-z0-9-]*pci' | sort -u
for i in $(seq 1 60); do timeout 15 scripts/guest.sh ssh true 2>/dev/null && break; sleep 3; done
scripts/guest.sh ssh 'uname -a'

step "3/6 start Patchbay i2c-virtio, supervisor tooling, serial heartbeat"
scripts/longrun.sh --setup
scripts/guest.sh ssh 'pbprobe i2c-write 1 0x50 0x10 0x42; pbprobe i2c-read 1 0x50 0x10 1; pbprobe i2c-read 1 0x28 0x00 1'

summ(){ python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print('  '+', '.join(f'{k}={d[k]}' for k in ('mutator','seed','mutations_logged','io_errors','silent_corruptions','driver_alive','kernel_alive','recovered_benign_iter_ok')))" "$1"; }
step "4/6 benign control session"
scripts/i2c-session.sh benign 0 0 2 120 >/dev/null; summ "$OUT/short-i2c-benign-s0.json"

step "5/6 fault cases (seeded, replayable)"
scripts/i2c-session.sh used_id_oob 5 0.1 2 120 >/dev/null; summ "$OUT/short-i2c-used_id_oob-s5.json"
scripts/i2c-session.sh silent_corrupt 42 0.2 2 120 >/dev/null; summ "$OUT/short-i2c-silent_corrupt-s42.json"
echo "  first corrupt bytes seen by the guest (status was OK):"
grep -m3 'SAB CORRUPT' "$OUT/guest-i2c-silent_corrupt-s42.log" | sed 's/^/    /'
echo "  backend events for the same seed:"; head -2 "$OUT/events-i2c-silent_corrupt-s42.jsonl" | sed 's/^/    /'

step "6/6 report"
python3 scripts/report.py --results "$OUT" --out "$OUT/report"
echo "open $OUT/report/index.html"
