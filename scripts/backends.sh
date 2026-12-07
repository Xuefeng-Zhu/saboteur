#!/bin/bash
# Start fresh blk + i2c backends (listening BEFORE qemu starts). usage: scripts/backends.sh start TAG [i2c-mutator seed rate after] | stop
REPO=$(cd "$(dirname "$0")/.." && pwd); cd "$REPO"
B=host/target/release/saboteur
case "$1" in
 stop) pkill -f "^$B " ; sleep 1 ;;
 start)
   TAG=${2:-run}; M=${3:-benign}; S=${4:-0}; R=${5:-0}; A=${6:-0}
   pkill -f "^$B " ; sleep 1; rm -f /tmp/saboteur-blk.sock /tmp/saboteur-i2c.sock /tmp/saboteur-ctl.sock /tmp/saboteur-i2c-ctl.sock
   setsid nohup $B --socket /tmp/saboteur-blk.sock --control /tmp/saboteur-ctl.sock --mutator benign --seed 0 --rate 0 \
       --event-log logs/events-blk-$TAG.jsonl > logs/backend-blk-$TAG.log 2>&1 < /dev/null &
   setsid nohup $B --device i2c --socket /tmp/saboteur-i2c.sock --control /tmp/saboteur-i2c-ctl.sock --mutator $M --seed $S --rate $R --after $A \
       --event-log logs/events-i2c-$TAG.jsonl > logs/backend-i2c-$TAG.log 2>&1 < /dev/null &
   for i in $(seq 1 20); do [ -S /tmp/saboteur-i2c.sock ] && [ -S /tmp/saboteur-blk.sock ] && break; sleep 0.2; done
   ls /tmp/saboteur-*.sock ;;
 *) echo "usage: $0 start TAG [mutator seed rate after] | stop"; exit 1;;
esac
