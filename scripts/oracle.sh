#!/bin/bash
# Host-side oracles for a Saboteur run. Reads guest serial/SSH markers and backend event-log.
# usage: scripts/oracle.sh summarize <guest.log> <event.jsonl> [duration_s]
set -e
cmd=${1:-summarize}
guest_log=${2:-logs/guest-oracle.log}
event_log=${3:-logs/events.jsonl}
dur=${4:-0}
case "$cmd" in
 summarize)
   hb=$(grep -c 'SAB HB ' "$guest_log" 2>/dev/null || true)
   iters=$(grep -c 'SAB ITER ok' "$guest_log" 2>/dev/null || true)
   corrupt=$(grep -c 'SAB CORRUPT' "$guest_log" 2>/dev/null || true)
   ioerr=$(grep -c 'SAB IOERR' "$guest_log" 2>/dev/null || true)
   downs=$(grep -c 'SAB SUPERVISOR driver_down' "$guest_log" 2>/dev/null || true)
   ups=$(grep -c 'SAB SUPERVISOR driver_up' "$guest_log" 2>/dev/null || true)
   muts=$(wc -l < "$event_log" 2>/dev/null || echo 0)
   restarts_ms=$(grep 'SAB SUPERVISOR driver_up' "$guest_log" 2>/dev/null | sed -n 's/.*restart_ms=\([0-9]*\).*/\1/p' | paste -sd, -)
   # hang heuristic: last HB older than N seconds while process still expected to run — caller decides
   echo "{"
   echo "  \"heartbeats\": $hb,"
   echo "  \"iters_ok\": $iters,"
   echo "  \"silent_corruptions\": $corrupt,"
   echo "  \"io_errors\": $ioerr,"
   echo "  \"driver_downs\": $downs,"
   echo "  \"driver_ups\": $ups,"
   echo "  \"mutations_logged\": ${muts:-0},"
   echo "  \"restart_ms_samples\": [${restarts_ms}],"
   echo "  \"kernel_alive\": $([ "$hb" -gt 0 ] && echo true || echo false)"
   echo "}"
   ;;
 check-driver)
   # live probe via guest.sh ssh
   scripts/guest.sh ssh 'pidin -p devb-virtio | awk "NR>1{found=1} END{exit !found}"' && echo DRIVER_ALIVE || echo DRIVER_DEAD
   ;;
 *) echo "usage: $0 summarize <guest.log> <event.jsonl> | check-driver"; exit 1;;
esac
