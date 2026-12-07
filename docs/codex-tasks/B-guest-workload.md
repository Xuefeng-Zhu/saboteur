# Codex task B: QNX guest workload + simple supervisor (C, defensive test harness)

Context: Saboteur is a LOCAL, defensive robustness-testing harness for the QNX Global Hackathon (category: low-level software).
It is analogous to fault-injection / conformance test suites (like Linux's virtio hardening tests). Everything runs in a local
QEMU VM on one machine; nothing is published or sent anywhere. The purpose is to confirm that when a storage device behaves
badly, the QNX microkernel contains the failure to the user-space driver (devb-virtio) and the kernel/system survives.

Your part is purely the GUEST-SIDE measurement code. It does NOT attack anything. It writes data, reads it back, checksums it,
and prints heartbeats, so the host can tell whether I/O succeeded, hung, or returned corrupt data. Write standard portable C.

Target OS: QNX 8.0 (POSIX). Will be compiled on the host with: qcc -Vgcc_ntox86_64 -O2 -o sab_workload sab_workload.c
Put files in guest/ : guest/sab_workload.c and guest/sab_supervisor.sh

## guest/sab_workload.c  (POSIX C, compiles clean with qcc and also with gcc on Linux for local unit-ish testing)
A pattern write/readback/checksum loop over a file path on the mounted test filesystem (default /sab/pat), used to detect
silent corruption and I/O hangs.
CLI: sab_workload [--path P] [--seed N] [--block-bytes B(default 4096)] [--blocks K(default 256)] [--iters I(default 0=infinite)]
     [--hb-ms M(default 1000)] [--fsync]
Behavior:
- Seed a small deterministic PRNG (splitmix64 is fine) from --seed. For each iteration:
  - For each block index 0..K: generate a deterministic pattern from (seed, iter, block) filling B bytes; pwrite() it at
    offset block*B; if --fsync, fsync the fd.
  - Then for each block: pread() it back and recompute the expected pattern; compare. Maintain a CRC32 (standard poly 0xEDB88320)
    over read-back data per iteration.
- Print line-buffered status lines to stdout (this is the serial console the host watches). Exact formats (keep stable, parseable):
  - Heartbeat at least every --hb-ms during the loop: `SAB HB t=<unix_ms> iter=<i> blk=<b>`
  - On a successful full iteration: `SAB ITER ok iter=<i> crc=<hex8>`
  - On a readback mismatch (THIS is the silent-corruption signal; the write/read syscalls returned success):
    `SAB CORRUPT iter=<i> blk=<b> off=<bytes> exp=<hex8_firstword> got=<hex8_firstword>` then continue (do not exit).
  - On a write/read syscall error: `SAB IOERR iter=<i> blk=<b> errno=<n> op=<read|write>`
- Use clock_gettime(CLOCK_REALTIME) for unix_ms. setvbuf(stdout,NULL,_IOLBF,0) so lines flush over serial.
- Exit 0 after --iters iterations (if >0); print `SAB DONE iters=<i>` at the end.

## guest/sab_supervisor.sh  (POSIX sh for QNX ksh/sh)
A SIMPLE supervisor (not slm) that restarts the storage driver if it dies, and measures restart time.
- Args: $1 = relaunch command string (e.g. "devb-virtio virtio qsize=64"), default that value; env MOUNT=/sab DEV=/dev/hd1 FS=qnx6.
- Loop every 0.5s: check `pidin -p devb-virtio` (or `pidin | grep devb-virtio`). 
  - When it disappears, print `SAB SUPERVISOR driver_down t=<unix_ms>` (use `date +%s` *1000 approx; QNX date supports %s), then
    run the relaunch command in the background, wait until `pidin` shows it again, remount if needed
    (`mount -t $FS $DEV $MOUNT` if not mounted), then print `SAB SUPERVISOR driver_up t=<unix_ms> restart_ms=<delta>`.
- Print `SAB SUPERVISOR up t=<unix_ms>` once at start. Keep it small and readable; comment the QNX-specific bits.

## Acceptance (do these yourself):
- Compile the C on the host with BOTH: `gcc -O2 -Wall -Wextra -o /tmp/sab_workload_gcc guest/sab_workload.c` (must be warning-clean)
  and confirm a quick local run against a temp file works:
  `/tmp/sab_workload_gcc --path /tmp/sabtest --blocks 16 --iters 2 --seed 1` prints SAB ITER ok lines and SAB DONE, exit 0.
- `shellcheck guest/sab_supervisor.sh` if available (ok to skip if not installed), else eyeball for sh portability.
Do NOT run QEMU or touch the Rust host backend. Leave files in the working tree; the orchestrator commits.
Finish with a short summary of what each file does and the local test output you saw.
