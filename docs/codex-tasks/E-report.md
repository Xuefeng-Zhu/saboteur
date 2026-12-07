# Codex task E: JSON + static HTML report generator (QA reporting only)

Context: Saboteur is a local QA harness that checks QNX drivers recover when an emulated virtio device
misbehaves. Write ONLY a report generator over already-measured result files. Never invent numbers:
a value missing from the input must be `null` in JSON and "not measured" in HTML.

## scripts/report.py (Python 3 stdlib only)
`python3 scripts/report.py [--results results] [--out results/report] [--glob 'short-*.json']`
Input: every results/short-*.json (one session each). Schemas differ; normalize each into a "case":
- id: filename stem without "short-"
- device: field `device` if present, else "virtio-i2c" if "i2c" in the filename, else "virtio-blk"
- driver: field `driver`, else "devb-virtio" for virtio-blk, else null
- mutator: field `mutator`, else parse from filename `short-<mutator>-s<seed>.json` (mutator may contain
  `_` and `-raw`; seed is the trailing s<digits>, possibly followed by `-replay`); seed likewise
- crashed: true if `driver_alive` is false, or `driver_downs` > 0; false if `driver_alive` is true and
  driver_downs is 0 or missing; null if neither field exists
- hung: true if any of `hang`, `workload_timed_out`, `workload_stalled` is true; false if at least one
  of them exists and none is true; null otherwise
- silent_corruptions: int field or null
- io_errors: int or null
- kernel_alive: bool or null
- restart_ms_samples: list (may be empty) or null
- recovered: field `recovered_benign_iter_ok` or null
- replay: field `replay`, else field `replay_command`, else a generated hint
  `scripts/short-run.sh <mutator> <seed>` for virtio-blk / `scripts/i2c-session.sh <mutator> <seed>` for
  virtio-i2c, and set `replay_generated: true` so the HTML can label it "(suggested, not the original
  command)"
- raw: links (relative paths) to results files whose names contain the same `<mutator>-s<seed>`
  (guest-*.log, events-*.jsonl), plus fields `guest_log` / `events` if present
- notes: `observation` or `note` field if present
- is_control: mutator == "benign"
Also mark replay duplicates (id ending in -replay) with `replay_of` = id without the suffix.
Finding = a non-control case with crashed true, hung true, or silent_corruptions > 0.

Output results/report/report.json:
{"generated_at": ISO8601 with local offset, "inputs": [file list],
 "summary": {"cases_run": n (excluding replay duplicates), "fault_cases": n non-control,
   "crashes": n, "hangs": n, "silent_corruption_cases": n, "silent_corrupt_bytes_total": sum or null,
   "kernel_survived_pct": 100*alive/(cases with kernel_alive known) rounded 1 dp, plus "kernel_known": n,
   "median_restart_ms": median of all restart samples or null if none, "restart_samples": n},
 "by_device": {device: same summary}, "cases": [...], "findings": [{id, kind: crash|hang|silent_corruption,
   device, mutator, seed, replay, replay_generated}]}
results/report/index.html: one self-contained static page (inline CSS, no JS, no external assets):
title "Saboteur run report", summary tiles, per-device table, findings table with replay command in
<code>, all cases table with raw-log links (relative to results/report/, i.e. ../guest-...log), and a
footer stating "Every number is read from results/*.json; empty cells were not measured."
Escape all text with html.escape.

## tests/test_report.py (unittest, stdlib)
Build a temp results dir with 3 small fake inputs covering: i2c schema with corruption + replay field;
blk schema with only `driver_alive`/`workload_timed_out`; a file missing kernel_alive. Assert the
normalization rules above (crashed/hung null handling, replay_generated, kernel_survived_pct uses
only known cases, median null when no samples, -replay excluded from cases_run).

## Acceptance (run yourself, fix until green)
- `python3 -m unittest tests/test_report.py -v`
- `python3 scripts/report.py` on the real results/ dir succeeds; print the summary JSON.
Do not edit any file in results/ except creating results/report/. Do not touch host/ or guest/.
Leave the tree dirty; the orchestrator reviews and commits.
