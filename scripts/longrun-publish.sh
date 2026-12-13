#!/bin/bash
# Split a finished long run into a public part (results/) and a private part (private/, gitignored).
# Public: virtio-i2c (third-party driver) raw logs + case JSON, the public-mode report (QNX-supplied driver
# cases reduced to category counts), and a long-run log with QNX-supplied-driver case lines reduced to outcome
# categories. Private: devb-virtio raw logs, case JSON, the full private report and the unredacted run log.
# usage: scripts/longrun-publish.sh results/longrun-YYYYMMDD
set -eu
REPO=$(cd "$(dirname "$0")/.." && pwd); cd "$REPO"
PUB=${1:?results/longrun-dir}; NAME=$(basename "$PUB"); PRIV=private/$NAME
mkdir -p "$PRIV"
python3 scripts/report.py --results "$PUB" --out "$PUB/report" > "$PUB/summary-public.json"
cp -r "$PUB" "$PRIV/all"
python3 scripts/report.py --private --results "$PRIV/all" --out "$PRIV/report" > "$PRIV/summary-private.json"
cp "$PUB/longrun.log" "$PRIV/longrun.log"
# move devb-virtio (blk) per-case files out of the public tree
for f in "$PUB"/short-*.json "$PUB"/guest-*.log "$PUB"/events-*.jsonl; do
  case $(basename "$f") in *-i2c-*) ;; *) mv "$f" "$PRIV/";; esac
done
# Public log: keep i2c lines; collapse devb-virtio (blk) case lines to one category-count line per cycle.
# Per-case blk outcome lines, even without mutator names, would map to mutators by position, because the
# blk case order is fixed in scripts/longrun.sh.
python3 - "$PUB/longrun.log" <<'PY'
import json,re,sys
from collections import Counter
p=sys.argv[1]; out=[]; cyc=1; buf=[]
def flush(cyc):
    global buf
    if not buf: return
    c=Counter(); ts=buf[-1][0]
    for _,d in buf:
        c["cases"]+=1
        c["crash"]+= d.get("driver_alive") is False
        c["hang"]+= bool(d.get("hang"))
        c["silent_corruption"]+= (d.get("silent_corruptions") or 0)>0
        c["forced_restart"]+= d.get("forced_restart_ms") is not None
        c["kernel_alive"]+= d.get("kernel_alive") is True
        c["recovered"]+= d.get("recovered_benign_iter_ok") is True
    out.append(f"{ts} cycle {cyc} blk (devb-virtio, details private): cases={c['cases']} crash={c['crash']} "
               f"hang={c['hang']} silent_corruption={c['silent_corruption']} forced_restart={c['forced_restart']} "
               f"kernel_alive={c['kernel_alive']}/{c['cases']} recovered={c['recovered']}/{c['cases']}\n")
    buf=[]
for line in open(p):
    m=re.search(r'COLD BOOT #(\d+)', line)
    if m:
        flush(cyc); cyc=int(m.group(1))
    mm=re.match(r'(\S+ \S+ \S+) case blk \S+ s\d+ r\S+: (\{.*\})$', line.rstrip())
    if mm:
        buf.append((mm.group(1), json.loads(mm.group(2)))); continue
    flush(cyc)
    out.append(re.sub(r'blk [a-z_]+-s\d+', 'blk case', re.sub(r'(before|after) blk \S+ s\d+', r'\1 blk case', line)))
flush(cyc)
hdr=("# Public long-run log. virtio-i2c (Patchbay) case lines are kept as recorded.\n"
     "# virtio-blk (QNX devb-virtio) case lines are collapsed to one category-count line per cycle, placed\n"
     "# after that cycle's blk cases; per-case mutator, seed and outcome details are kept privately pending triage.\n")
open(p,'w').write(hdr+''.join(out))
PY
ls "$PUB" | head; echo "private: $PRIV"
