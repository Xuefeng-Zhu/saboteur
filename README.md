# Saboteur

Saboteur is a local QNX 8.0 QA harness that uses Rust and rust-vmm to emulate vhost-user virtio devices and inject spec-violating responses.

## Why it matters

Drivers trust devices to follow the protocol. Linux is hardening its virtio drivers against untrusted hosts for confidential computing, which is the same trust boundary. ISO/SAE 21434 expects robustness testing of interfaces. QNX drivers run as user-space processes. A bad device may take down its driver, but the microkernel should stay up. Saboteur measures driver survival, kernel liveness, and whether benign I/O resumes.

## What it does

The `blk` personality exposes a RAM-backed disk. The `i2c` personality emulates a 24C02-style EEPROM at address `0x50` and NAKs other addresses. Use `host/target/release/saboteur --list-mutators` to print the catalog. The IDs refer to the device-side rules in [docs/rules.md](docs/rules.md). The catalog describes implementation behavior. Guest effects outside the recorded sessions are (unverified).

The rule table was drafted with an LLM from the Virtio 1.2 device-side requirements and then checked by hand against the spec text; see [How the table was built](docs/rules.md#how-the-table-was-built-llm-assisted-then-checked-against-the-text).

```text
MUTATOR              RULE   DESCRIPTION
benign               -      Serve requests without mutation
used_idx_fwd         R1     Advance the used index past real completions
used_idx_back        R1     Move the used index backward
used_len_huge        R2     Report a length larger than the writable buffer
used_len_zero        R2     Report a zero used length on a read
used_id_oob          R3     Report a used ID outside the queue
used_id_dup          R3     Complete the same descriptor head twice
bad_status           R7     Return an invalid status byte
cfg_capacity_zero    R4     Report zero disk capacity
cfg_capacity_huge    R4     Report an oversized disk capacity
cfg_capacity_flap    R4     Change disk capacity on config reads
feat_drop_version1   R5     Omit VIRTIO_F_VERSION_1
feat_extra_bits      R5     Offer reserved or unknown feature bits
irq_storm            R6     Signal the used queue repeatedly
irq_none             R6     Complete without signaling the used queue
hang                 R6     Drop completions
silent_corrupt       R7     Flip read-data bits while reporting success
wrong_completion     R7     Swap two payloads and complete out of order (blk only)
needs_reset          R8     Emulate NEEDS_RESET by dropping completions
```

The workload reports progress, I/O errors, and successful reads with mismatched data. The session scripts check driver PIDs and benign I/O after a fault. The long-run kernel oracle requires both an advancing serial heartbeat and an SSH response. The backend writes mutation events as JSON lines. `scripts/report.py` builds HTML and JSON from case summaries. In public mode, findings against QNX-supplied drivers are reported as category counts; details are kept private pending triage.

## Architecture

```mermaid
flowchart LR
    subgraph Host
        runners["scripts/longrun.sh and scripts/i2c-session.sh"]
        ctl["Unix control sockets"]
        blk["Saboteur blk backend"]
        i2c["Saboteur i2c backend"]
        events["JSONL event log"]
        cases["Case summary JSON"]
        report["scripts/report.py"]
        runners --> ctl
        ctl --> blk
        ctl --> i2c
        blk --> events
        i2c --> events
        events --> runners
        runners --> cases --> report
    end
    subgraph QEMU["QEMU TCG"]
        vblk["vhost-user-blk-pci"]
        vi2c["vhost-user-i2c-pci"]
        mem["Shared memfd guest memory"]
    end
    subgraph Guest["QNX 8.0 guest"]
        db["devb-virtio"]
        di["Patchbay i2c-virtio"]
        raw["sab_raw_io"]
        work["sab_i2c_workload"]
        sup["Driver supervisor"]
        hb["Serial heartbeat (SAB KHB)"]
        raw --> db
        work --> di
        sup --> di
    end
    blk <-->|vhost-user| vblk
    i2c <-->|vhost-user| vi2c
    blk <--> mem
    i2c <--> mem
    db <--> vblk
    di <--> vi2c
    hb -->|serial log| runners
    runners <-->|SSH and workload logs| raw
    runners <-->|SSH and workload logs| work
    sup -->|supervisor log| runners
```

## Tested with

QNX SDP 8.0, x86_64 QEMU 10.0.13 under TCG, `qcc -Vgcc_ntox86_64`, Rust stable, and Patchbay `bd2ffcd`. The VM runs under TCG because nested KVM hangs on the dev box.

## Build and run

From the repository root, with the QNX SDP installed at `~/qnx800`. The guest helper uses the host SSH public key, the QEMU bridge setup at `/workspace/qnx-hackathon/setup-virbr0.sh`, and `/opt/qnx-vm/sab` by default. The image snippet uses absolute paths for the Patchbay executables.

```sh
(cd host && cargo build --release)
source ~/qnx800/qnxsdp-env.sh
qcc -Vgcc_ntox86_64 -O2 -o guest/sab_workload guest/sab_workload.c
qcc -Vgcc_ntox86_64 -O2 -o guest/sab_raw_io guest/sab_raw_io.c
qcc -Vgcc_ntox86_64 -O2 -o guest/sab_i2c_workload guest/sab_i2c_workload.c
scripts/fetch-patchbay.sh
scripts/guest.sh build
mkdir -p logs
scripts/backends.sh start i2c-benign
scripts/guest.sh start
```

`scripts/longrun.sh` cold-boots the guest and starts fresh backends itself. Its case summaries go into the output directory supplied as the second argument. 

```sh
scripts/longrun.sh 3700 results/longrun
python3 scripts/report.py --results results/longrun --out results/longrun/report
```

Open `results/longrun/report/index.html` for the HTML report. For an I2C-only report bundle, pass `--glob 'short-i2c-*.json'` to scope the inputs.

Short end-to-end demo: `scripts/demo.sh` (result: TBD). The [codelab](docs/codelab.md) walks through the existing I2C session commands.

## Results

### Long run

<!-- LONGRUN-RESULTS -->
TBD (long run in progress; numbers filled in only after measurement).

### Short I2C sessions (Dec 11)

The recorded short sessions used Patchbay's `i2c-virtio` driver. Recovery means a benign iteration succeeded after fault injection ended.

| Mutator (rule) | Seed | Rate | Fault events | Workload result | Driver | Kernel | Recovered |
|---|---|---|---|---|---|---|---|
| benign (control) | 0 | 0 | 0 | 3/3 iters ok | alive, same PID | alive | yes |
| hang (R6) | 99 | 0.05 | 13 dropped completions | 13 EIO, 0 corrupt, max op 1023.7 ms (guest clock) | alive, same PID, 13 timeout resets | alive | yes |
| used_id_oob (R3) | 5 | 0.1 | 23 out-of-range used IDs | 23 EIO, 0 corrupt | alive, same PID, 0 restarts | alive | yes |
| bad_status (R7) | 7 | 0.1 | 25 invalid status bytes | 24 EIO, 0 corrupt | alive, same PID | alive | yes |
| used_len_zero (R2) | 3 | 0.1 | 21 zero used lengths | 19 EIO, 0 corrupt | alive, same PID | alive | yes |
| silent_corrupt (R7) | 42 | 0.2 | 15 reads with 1–8 bit flips, status OK | 53 corrupt bytes, 0 EIO | alive, same PID | alive | yes |

The successful status on corrupted reads made the end-to-end byte comparison the integrity oracle. [Recorded I2C fault sessions](results/dec11-i2c-faults.txt)

## Limitations

- For feature or config mutations, select the mutator before a cold boot for each case (unverified). QEMU may filter feature bits before exposing them to the guest (unverified).
- Restart the backend for a new QEMU session because the backend does not recreate its socket after a session ends (unverified).
- Vhost-user cannot set the real PCI/MMIO `DEVICE_NEEDS_RESET` bit. The backend emulates it by dropping completions.
- I2C has no capacity config for these tests. `wrong_completion` pairing is specific to the block personality (unverified on I2C).
- Supervisor `restart_ms` has one-second resolution. The recorded I/O timings describe TCG and are not representative of hardware timing (unverified on hardware).

## Third-party

Patchbay uses MIT. The rust-vmm crates use Apache-2.0 or BSD licenses.

## License

Saboteur is licensed under [Apache-2.0](LICENSE).
