# Codex task D: QNX guest I2C read/write verifier + generic driver supervisor

Context: Saboteur is a local QA harness (QNX Global Hackathon) that checks whether QNX drivers
recover cleanly when an emulated virtio device misbehaves. Your job is ONLY benign guest tooling:
a measurement program that writes known bytes to a simulated I2C EEPROM and reads them back,
and a small supervisor script. You do not write any device or fault code.

The simulated device (host side, already designed, do not implement it in the guest tool):
24C02-style EEPROM at 7-bit address 0x50, 256 bytes, 1-byte register (word) address,
auto-increment, wraps at 256. Write = [reg, d0, d1, ...]. Read = write [reg] (no stop) then read N.
Any other slave address NAKs (driver returns an error).

The QNX I2C master is Patchbay's i2c-virtio, at /dev/i2c1. Reference for the exact devctl usage:
third_party/Patchbay/driver/tools/pbprobe.c (DCMD_I2C_SEND and DCMD_I2C_SENDRECV with
i2c_send_t / i2c_sendrecv_t from <hw/i2c.h>). Copy that style.

## guest/sab_i2c_workload.c
CLI: sab_i2c_workload [--dev /dev/i2c1] [--addr 0x50] [--iters N (0=forever)] [--blocks B (default 16)]
     [--chunk C (default 16, max 32)] [--seed S] [--hb-ms M (default 500)] [--sim]
Per iteration, for block b in 0..B-1: reg = (b*C) % 256. Fill C bytes with a deterministic pattern of
(seed, iter, b, i) (splitmix-style mix, same spirit as guest/sab_workload.c). Write them at reg
(one DCMD_I2C_SEND with stop=1, payload [reg, C bytes]). Then read back C bytes at reg
(DCMD_I2C_SENDRECV, send [reg], recv C, stop=1). Compare.
Output lines (line-buffered stdout, exact tags because host oracles grep them):
- heartbeat at most every hb-ms: `SAB HB t=<unix_ms> iter=<i> blk=<b>`
- devctl error: `SAB IOERR iter=<i> blk=<b> errno=<n> op=write|read` (continue with next block)
- mismatch after a successful read: `SAB CORRUPT iter=<i> blk=<b> off=<byte offset in chunk> exp=<hex2> got=<hex2>`
  (one line per mismatching byte, cap 8 lines per block)
- end of iteration with no IOERR/CORRUPT in it: `SAB ITER ok iter=<i> crc=<crc32 hex8 of all bytes read>`
  else `SAB ITER bad iter=<i> ioerr=<n> corrupt=<n>`
- end: `SAB DONE iters=<n>`
Also measure per-op latency on CLOCK_MONOTONIC and at the end print
`SAB LAT ops=<n> max_ms=<x> p50_ms=<y>` (guest clock; informational).
If --dev cannot be opened: `SAB IOERR iter=0 blk=0 errno=<n> op=open`, retry open every 500 ms
(the driver may be restarting) while still printing heartbeats; never exit early except at --iters.
--sim: no devctl; use an in-process 256-byte EEPROM with the same semantics, so the program can be
tested with plain gcc on Linux. Guard all QNX headers/devctl with #ifdef __QNX__ so the file compiles
on Linux (where only --sim works; without --sim on Linux print an error and exit 2).
Add a hidden test hook `--sim-flip K`: in sim mode, flip bit 0 of the K-th byte returned by reads
(global byte counter, 0 = off) so the corruption path can be tested.

## guest/sab_driver_supervisor.sh
Generalize guest/sab_supervisor.sh (do not modify that file) to any driver:
env DRIVER=<process name> (required), RELAUNCH="<command>" (required), WAITPATH=<path to waitfor
after relaunch, optional>. Same output tags: `SAB SUPERVISOR up t=..`, `SAB SUPERVISOR driver_down t=..`,
`SAB SUPERVISOR driver_up t=.. restart_ms=..`. Detect the driver with pidin like the original.
Poll every 0.5 s. QNX sh (ksh-like) compatible; no bash-isms.

## Acceptance (run these yourself and fix until they pass)
- `gcc -O2 -Wall -Wextra -Werror -o /tmp/sab_i2c_workload guest/sab_i2c_workload.c`
- `/tmp/sab_i2c_workload --sim --iters 3 --blocks 16 --seed 7` -> 3 `SAB ITER ok`, `SAB DONE iters=3`
- `/tmp/sab_i2c_workload --sim --iters 1 --sim-flip 5` -> at least one `SAB CORRUPT`
- QNX build: `source ~/qnx800/qnxsdp-env.sh && qcc -Vgcc_ntox86_64 -O2 -Wall -Wextra -Werror -o guest/sab_i2c_workload guest/sab_i2c_workload.c`
  must succeed with no warnings.
- `sh -n guest/sab_driver_supervisor.sh`
Do not touch host/ Rust code, do not run QEMU, do not use the network. Leave the tree dirty; the
orchestrator reviews and commits.
