# Point Saboteur at your own QNX virtio driver

Run host commands from the repository root. The recorded I2C example uses Patchbay at `bd2ffcd`. Steps marked (unverified) include commands or driver adaptations that were not exercised for this codelab.

## 1. Check prerequisites (unverified)

Use a Linux host with Rust stable, Python 3, QNX SDP 8.0, QEMU 10.0.13 with the relevant vhost-user PCI device, and SSH access to the guest. The development VM uses TCG because nested KVM hangs. The guest scripts expect a usable SSH key and the bridge setup described in the [README](../README.md).

```sh
source ~/qnx800/qnxsdp-env.sh
rustc --version
python3 --version
qemu-system-x86_64 --version
qemu-system-x86_64 -device help | grep -F vhost-user-i2c-pci
test -r ~/.ssh/id_ed25519.pub
```

Expect version lines, a device entry for `vhost-user-i2c-pci`, and a silent successful key check.

## 2. Build the host and guest tools (unverified as a complete sequence)

```sh
(cd host && cargo build --release)
qcc -Vgcc_ntox86_64 -O2 -o guest/sab_i2c_workload guest/sab_i2c_workload.c
scripts/fetch-patchbay.sh
host/target/release/saboteur --list-mutators
```

Expect a Cargo release build, the QNX workload binary, executable listings for Patchbay's `i2c-virtio` and `pbprobe`, and a table headed `MUTATOR RULE DESCRIPTION`.

## 3. Pick or add a device personality (unverified for a new personality)

Use `--device i2c` for an I2C driver that can exercise an EEPROM. In [main.rs](../host/src/main.rs), the `"i2c"` match arm constructs an `Arc<I2cBackend>` and passes it to `run`. The `Controlled` implementation locks the backend state for `stats_json` and `set_mutator`. The latter installs a new mutator and resets the I2C request counter.

For a different device protocol, use [i2c.rs](../host/src/i2c.rs) as the starting point. Register a module and a new `--device` match arm in `main.rs`. Implement `VhostUserBackend` with the bitmap and vring types required by `run`, and implement `Controlled` to expose counters and replace the mutator. In your queue handler, decode the request and compute the device's ordinary response before passing it to the mutator. The core of the new handler has this shape (unverified).

```rust
let (mut status, mut used_len, mut data) = state.execute(&request, writable_len);
let (outcome, used_plan) = state.mutator.plan(
    request_number,
    head,
    queue_size,
    &mut status,
    &mut used_len,
    &mut data,
    writable_len,
);
```

Use the resulting status, payload and used-ring plan when completing a request. On `Outcome::Drop`, skip the completion. Define what `Outcome::Hold` means for your protocol. I2C treats it as a normal completion. Follow the I2C handler for mutation logging and queue notification.

```sh
(cd host && cargo build --release)
host/target/release/saboteur --help
```

Expect a successful build and a `--device` option. Update the option help and unknown-device diagnostic in `main.rs` when registering a personality.

## 4. Add the driver to the image (unverified for a custom driver)

Build your driver for the QNX guest and add an entry to `guest/mkqnximage/snippets/system_files.custom`. Use the Patchbay entry as the pattern, with your actual executable name and absolute host build path.

```text
[uid=0 gid=0 perms=755] bin/my-driver=/absolute/path/to/my-driver
```

```sh
scripts/guest.sh build
```

Expect an x86_64 QNX image build. After boot, check the installed executable with `scripts/guest.sh ssh 'ls -l /system/bin/my-driver'`. Expect the driver to be listed with execute permissions.

## 5. Configure QEMU and boot (unverified for a custom driver)

In `guest/mkqnximage/snippets/qemu_options.custom`, keep the shared memfd configuration. The I2C arguments use a socket chardev without reconnect.

```text
-chardev socket,id=sab1,path=/tmp/saboteur-i2c.sock -device vhost-user-i2c-pci,chardev=sab1
```

For a new personality, use the QEMU vhost-user PCI frontend for that protocol and match the chardev path to the backend's `--socket` (unverified). Rebuild after editing the snippet. Start the backend before QEMU.

```sh
scripts/guest.sh build
mkdir -p logs
scripts/backends.sh start i2c-benign
scripts/guest.sh start
scripts/guest.sh ssh 'uname -a'
```

Expect socket paths, a QEMU command line containing the chardev and PCI device, and a QNX 8.0 identification line after the guest is reachable.

## 6. Write a workload and check the benign path (unverified for a custom workload)

Use [sab_i2c_workload.c](../guest/sab_i2c_workload.c) as a model. Write a deterministic pattern, read it back through the driver, and compare the returned bytes. Flush tags as the workload runs so a blocked operation still leaves progress evidence.

| Tag | Meaning |
|---|---|
| `SAB HB t=… iter=… blk=…` | Workload progress before or between operations |
| `SAB IOERR iter=… blk=… errno=… op=…` | An operation returned an error |
| `SAB CORRUPT iter=… blk=…` | A successful read returned unexpected bytes |
| `SAB ITER ok iter=… crc=…` | A complete iteration passed its data comparison |
| `SAB ITER bad iter=… ioerr=… corrupt=…` | An iteration counted errors or corruption |
| `SAB LAT ops=… max_ms=… p50_ms=…` | Guest I/O latency summary from the I2C workload |
| `SAB DONE iters=…` | Workload finished |
| `SAB RAW WRITE ok` | Raw block tool finished writing its test pattern |
| `SAB SUPERVISOR up`, `driver_down`, `driver_up` | Supervisor startup, loss of the driver, and restart with `restart_ms` |
| `SAB KHB <timestamp>` | Independent guest heartbeat written to serial by the long-run harness |

For the Patchbay example, copy the tools used by the I2C session script and run the benign workload.

```sh
scp -o BatchMode=yes -o StrictHostKeyChecking=no \
    guest/sab_i2c_workload guest/sab_driver_supervisor.sh \
    "root@$(scripts/guest.sh ip):/tmp/"
scripts/guest.sh ssh 'pidin -p i2c-virtio -f a | awk "NR>1{f=1} END{exit !f}" ||
    (i2c-virtio -t 1000 -v --u 1 </dev/null >>/tmp/i2cv.log 2>&1 &)
    waitfor /dev/i2c1 5 && /tmp/sab_i2c_workload --iters 3 --blocks 16 --seed 7'
```

Expect `SAB ITER ok` lines with CRCs, followed by `SAB LAT` and `SAB DONE`. For your own driver, substitute its launch command, device path, and workload (unverified).

## 7. Run a seeded I2C session over the control socket

Each command on the Unix stream ends with a newline. `SET <mutator> <seed> <rate> <after>` installs a fresh mutator. `after` is the number of requests to serve before injection. `STATS` returns a JSON line. `LIST` returns the mutator table.

This protocol probe is (unverified). It reads the entire response to `LIST` by closing the write side of each connection.

```sh
python3 - <<'PY'
import socket

commands = ("LIST", "SET benign 0 0 0", "STATS")
for command in commands:
    with socket.socket(socket.AF_UNIX) as client:
        client.connect("/tmp/saboteur-i2c-ctl.sock")
        client.sendall((command + "\n").encode())
        client.shutdown(socket.SHUT_WR)
        with client.makefile() as response:
            print(response.read(), end="")
PY
```

Expect the catalog, `OK`, and a JSON object with `dev`, `reqs`, `naks`, `mutations`, `mutator`, and `seed`. The session script sends its own `SET` for the fault phase, reads `STATS`, then restores benign mode and checks recovery.

```sh
EVLOG=logs/events-i2c-i2c-benign.jsonl scripts/i2c-session.sh silent_corrupt 42 0.2 5
```

Expect `OK` from the fault-phase `SET`, followed by a JSON case summary. Match the recorded iteration count when replaying a recorded case. The command above uses the script default and the exact invocation is (unverified).

## 8. Read the oracles (unverified for the new run)

```sh
cat results/short-i2c-silent_corrupt-s42.json
grep -E 'SAB (CORRUPT|IOERR|ITER)|driver_pid_before=|recovery check' \
    results/guest-i2c-silent_corrupt-s42.log
```

Expect case JSON and tagged guest log lines. Check the workload exit status for a timeout and compare driver PIDs before and after the fault phase. A supervisor miss can be spurious when the PID is unchanged. Successful driver I/O can still produce `SAB CORRUPT` when the returned bytes differ. Look for `SAB ITER ok` in the benign recovery phase. For a long run, the kernel oracle also requires an advancing `SAB KHB` in the serial log alongside a successful SSH probe.

## 9. Replay the I2C finding by seed (unverified for the new run)

Keep the same mutator, seed, rate, iteration count, and workload request sequence. Store the replay separately so both event logs remain available.

```sh
RESULTS=results/i2c-replay EVLOG=logs/events-i2c-i2c-benign.jsonl \
    scripts/i2c-session.sh silent_corrupt 42 0.2 5
diff -u results/events-i2c-silent_corrupt-s42.jsonl \
    results/i2c-replay/events-i2c-silent_corrupt-s42.jsonl
```

Expect a replay case summary. Compare mutation request numbers and corrupt-byte lines. A matching event log produces no diff. The recorded I2C silent-corruption replay matched. Descriptor head IDs can vary with guest queue state. [Recorded I2C replay and fault sessions](../results/dec11-i2c-faults.txt)

## 10. Generate the I2C report (unverified for the new run)

```sh
python3 scripts/report.py --results results --glob 'short-i2c-*.json' --out results/report-i2c
ls results/report-i2c/index.html results/report-i2c/report.json
```

Expect summary JSON on stdout and both output files. Open the HTML to inspect device totals, findings, and case rows. In public mode, findings against QNX-supplied drivers are reported as category counts; details are kept private pending triage.
