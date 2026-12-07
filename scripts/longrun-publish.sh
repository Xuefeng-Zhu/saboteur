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
python3 - "$PUB/longrun.log" <<'PY'
import json,re,sys
p=sys.argv[1]; out=[]
for line in open(p):
    m=re.match(r'(\S+ \S+ \S+) case blk \S+ s\d+ r\S+: (\{.*\})$', line.rstrip())
    if m:
        d=json.loads(m.group(2)); cats=[k for k,v in (("crash",d.get("driver_alive") is False),("hang",d.get("hang")),
              ("silent_corruption",(d.get("silent_corruptions") or 0)>0),("forced_restart",d.get("forced_restart_ms") is not None)) if v]
        out.append(f"{m.group(1)} case blk (devb-virtio, details private): {','.join(cats) or 'no finding'} kernel_alive={d.get('kernel_alive')}\n")
    else:
        out.append(re.sub(r'blk [a-z_]+-s\d+', 'blk case', re.sub(r'(before|after) blk \S+ s\d+', r'\1 blk case', line)))
open(p,'w').writelines(out)
PY
ls "$PUB" | head; echo "private: $PRIV"
