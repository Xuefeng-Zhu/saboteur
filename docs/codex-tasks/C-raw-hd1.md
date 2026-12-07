# Codex task C: raw /dev/hd1 sector R/W verifier (QNX guest, defensive)

Context: Saboteur is a local defensive fault-injection harness for the QNX Global Hackathon.
Your job is ONLY the guest measurement tool that reads/writes raw disk sectors and checksums
them. It does not inject faults. It lets the host tell whether data read back matches what
was written (silent corruption oracle that bypasses the filesystem page cache).

Put files in guest/:
- guest/sab_raw_io.c
- (optional) update nothing else

## guest/sab_raw_io.c
POSIX C for QNX 8.0 (also compiles with gcc on Linux against a regular file for local tests).
CLI:
  sab_raw_io write  --dev /dev/hd1 --seed N --sector S --sectors K [--block-bytes 512]
  sab_raw_io verify --dev /dev/hd1 --seed N --sector S --sectors K [--block-bytes 512]
  sab_raw_io write-verify --dev ... (write then immediately verify without closing — for local tests only)

Behavior:
- Open device O_RDWR (verify may use O_RDONLY). Use lseek+read/write or pread/pwrite.
- Pattern: same idea as sab_workload — deterministic bytes from (seed, sector_index) via splitmix-ish mix.
  Sector index is the absolute sector number (S + i), so verify after a remount/mutator still matches.
- write: for i in 0..K-1: fill block with pattern(seed, S+i), pwrite at offset (S+i)*block_bytes. fsync at end.
  Print: `SAB RAW WRITE ok seed=<n> sector=<S> sectors=<K>`
- verify: for each sector pread and compare to expected pattern. Maintain CRC32 (poly 0xEDB88320) over all read bytes.
  On mismatch: `SAB CORRUPT iter=0 blk=<i> off=<byte_off> exp=<hex8> got=<hex8>` (reuse this exact tag so host oracles work)
  On syscall error: `SAB IOERR ...`
  Heartbeat every second: `SAB HB t=<unix_ms> iter=0 blk=<i>`
  If all match: `SAB ITER ok iter=0 crc=<hex8>`
  Always end with `SAB DONE iters=1` (or sectors checked).
- setvbuf line buffered. No other deps.

## Acceptance (run yourself):
- `gcc -O2 -Wall -Wextra -o /tmp/sab_raw_io guest/sab_raw_io.c`
- `dd if=/dev/zero of=/tmp/rawdisk bs=1k count=1024`
- `/tmp/sab_raw_io write --dev /tmp/rawdisk --seed 5 --sector 10 --sectors 20`
- `/tmp/sab_raw_io verify --dev /tmp/rawdisk --seed 5 --sector 10 --sectors 20` -> SAB ITER ok
- Flip a byte in the file and verify -> at least one SAB CORRUPT
Do not touch Rust host code or run QEMU. Leave working tree dirty; orchestrator commits.
