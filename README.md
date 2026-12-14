# Saboteur

Saboteur is a local QNX 8.0 QA harness that uses Rust and rust-vmm to emulate vhost-user virtio devices and inject spec-violating responses.

## Why it matters

Drivers trust devices to follow the protocol. Linux is hardening its virtio drivers against untrusted hosts for confidential computing, which is the same trust boundary. ISO/SAE 21434 expects robustness testing of interfaces. QNX drivers run as user-space processes. A bad device may take down its driver, but the microkernel should stay up. Saboteur measures driver survival, kernel liveness, and whether benign I/O resumes.

## What it does

The `blk` personality exposes a RAM-backed disk. The `i2c` personality emulates a 24C02-style EEPROM at address `0x50` and NAKs other addresses. Use `host/target/release/saboteur --list-mutators` to print the catalog. The IDs refer to the device-side rules in [docs/rules.md](docs/rules.md). The catalog describes implementation behavior. Guest effects outside the recorded sessions are (unverified).

The rule table was drafted with an LLM from the Virtio 1.2 device-side requirements and then checked by hand against the spec text; see [How the table was built](docs/rules.md#how-the-table-was-built-llm-assisted-then-checked-against-the-text).

```text
MUTATOR              RULE   DESCRIPTION
benign               -      correct RAM-backed disk, no mutation
used_idx_fwd         R1     jump used ring idx forward past real completions
used_idx_back        R1     move used ring idx backward
used_len_huge        R2     report used.len larger than writable buffer
used_len_zero        R2     report used.len = 0 on a read
used_id_oob          R3     used element id >= queue size
used_id_dup          R3     complete the same descriptor head twice
bad_status           R7     return an invalid/!=OK virtio-blk status byte
cfg_capacity_zero    R4     config capacity = 0
cfg_capacity_huge    R4     config capacity = huge (overflow-ish)
cfg_capacity_flap    R4     config capacity changes on each read
feat_drop_version1   R5     do not offer VIRTIO_F_VERSION_1
feat_extra_bits      R5     offer reserved/unknown feature bits
irq_storm            R6     signal the used queue many times per completion
irq_none             R6     complete requests but never signal the queue
hang                 R6     accept requests and never complete them
silent_corrupt       R7     flip bits in returned read data, status still OK
wrong_completion     R7     swap payloads between two pending requests; complete out of order
needs_reset          R8     emulate NEEDS_RESET: stop completing after trigger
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

### Prerequisites

Tested on Debian 13 (x86_64). A judge or new user needs:

- **QNX SDP 8.0** with a myQNX licence (provides `qcc` and `mkqnximage`). Scripts read `QNX_SDP` (default `~/qnx800`) and source `$QNX_SDP/qnxsdp-env.sh`.
- **QEMU** for x86_64 with the `vhost-user-blk-pci` and `vhost-user-i2c-pci` devices and `qemu-bridge-helper` (tested with Debian's QEMU 10.0.13).
- **Bridge networking**: `bridge-utils` (`brctl`, used by `mkqnximage --run` to pick `virbr0`), `iproute2`, `iptables`, `dnsmasq-base`, and `sudo`. [`scripts/setup-virbr0.sh`](scripts/setup-virbr0.sh) creates an idempotent `virbr0` NAT bridge (192.168.122.0/24) with dnsmasq DHCP and adds `allow virbr0` to `/etc/qemu/bridge.conf`; `scripts/guest.sh start` runs it with `sudo`. If you already have a libvirt `virbr0`, that works too.
- **`iputils-ping`** and **`net-tools`** (`mkqnximage --getip` needs `ping` and `arp`), and **`openssh-client`**.
- **Rust stable from rustup** (1.89 or newer; the Debian-packaged Rust 1.85 is too old for a locked dependency). `scripts/demo.sh` puts `~/.cargo/bin` first on `PATH`.
- **Python 3** (standard library only; tests use `unittest`), plus `git` and `make` for `scripts/fetch-patchbay.sh` (network access to GitHub).
- **An SSH key pair**: the public key is baked into the guest for `root`. `SSH_PUBKEY` defaults to `~/.ssh/id_ed25519.pub` (create one with `ssh-keygen -t ed25519` if needed).
- **A writable guest directory**: `GUEST_DIR` (default `/opt/qnx-vm/sab`).

On Debian or Ubuntu: `sudo apt install qemu-system-x86 bridge-utils iproute2 iptables dnsmasq-base iputils-ping net-tools openssh-client git make python3`, then install Rust with rustup.

KVM note: `mkqnximage`'s QEMU runner enables KVM by itself when `/dev/kvm` is writable. All recorded results ran under TCG (no `/dev/kvm` on the dev box, where nested KVM hangs the guest). The image snippet appends `-smp 4 -vga std -display none` to the QEMU command line.

### Steps

From the repository root:

```sh
export QNX_SDP=~/qnx800 GUEST_DIR=/opt/qnx-vm/sab     # defaults; GUEST_DIR must be writable
source "$QNX_SDP/qnxsdp-env.sh"
(cd host && cargo build --release)
qcc -Vgcc_ntox86_64 -O2 -o guest/sab_workload guest/sab_workload.c
qcc -Vgcc_ntox86_64 -O2 -o guest/sab_raw_io guest/sab_raw_io.c
qcc -Vgcc_ntox86_64 -O2 -o guest/sab_i2c_workload guest/sab_i2c_workload.c
scripts/fetch-patchbay.sh          # clones Patchbay at bd2ffcd into third_party/ and builds it
scripts/guest.sh build             # builds the QNX image in $GUEST_DIR (repo path substituted into the snippets)
scripts/demo.sh                    # cold boot + benign check + two seeded I2C fault cases + report
```

To boot a guest by hand instead of running the demo, start the backends before QEMU:

```sh
scripts/backends.sh start i2c-benign
scripts/guest.sh start             # sudo: runs scripts/setup-virbr0.sh, then mkqnximage --run under TCG
scripts/guest.sh ssh 'uname -a'    # retry until the guest answers (TCG boot takes a minute or more)
scripts/guest.sh stop
```

`scripts/longrun.sh` cold-boots the guest and starts fresh backends itself. Its case summaries go into the output directory supplied as the second argument. 

```sh
scripts/longrun.sh 3700 results/longrun
python3 scripts/report.py --results results/longrun --out results/longrun/report
```

Open `results/longrun/report/index.html` for the HTML report. For an I2C-only report bundle, pass `--glob 'short-i2c-*.json'` to scope the inputs.

Short end-to-end demo: `scripts/demo.sh [OUTDIR]` (cold-boots QNX 8.0 under TCG, checks Patchbay benign I2C, runs seeded `used_id_oob` and `silent_corrupt` cases, then builds a report). Last run, 2026-12-07: all 6 steps completed; benign control passed, `used_id_oob` seed 5 gave 6 injected faults and 6 EIO, `silent_corrupt` seed 42 gave 10 corrupt bytes with success status, kernel alive and benign I/O recovered in every case. Log and raw files: [results/demo-run/](results/demo-run/demo.log). From-scratch check, 2026-12-14: a fresh `git clone` of this repository, built and run with the steps above into a new `GUEST_DIR` (QEMU TCG), completed all 6 demo steps with the same counts (benign control passed; `used_id_oob` seed 5: 6 injected faults, 6 EIO; `silent_corrupt` seed 42: 10 corrupt bytes with success status; kernel alive and benign I/O recovered in all 3 cases). Log and outputs: [results/demo-fromscratch-20261214/](results/demo-fromscratch-20261214/fromscratch-run.log). The [codelab](docs/codelab.md) walks through the existing I2C session commands.

## Results

### Long run

<!-- LONGRUN-RESULTS -->
Measured run: `scripts/longrun.sh 3700 results/longrun-20261207b` (QNX 8.0 x86_64 guest on QEMU TCG, started 2026-12-07 10:46:32 PST, ended 11:49:38 PST). virtio-i2c raw logs and case JSON, the run log (virtio-blk cases collapsed to per-cycle category counts) and the public report are in [results/longrun-20261207b/](results/longrun-20261207b/); open `results/longrun-20261207b/report/index.html`. The early virtio-blk sessions against `devb-virtio` are summarized as category counts in [results/early-devb-virtio-summary.txt](results/early-devb-virtio-summary.txt); the benign baseline is in [results/dec8-benign-blk.txt](results/dec8-benign-blk.txt).

| Metric | Value |
|---|---|
| Duration | 3769 s (62 min 49 s) of wall clock; requested 3700 s |
| Cases run | 101 (52 virtio-blk against QNX `devb-virtio`, 49 virtio-i2c against Patchbay `i2c-virtio`), 5 cycles, 5 cold boots |
| Driver crashes | 3 (all virtio-blk; details withheld, see below); 0 for Patchbay |
| Hangs (guest operation exceeded its timeout) | 18 (17 virtio-blk, 1 virtio-i2c) |
| Silent corruption cases (wrong data, success status) | 10 cases, 702 corrupt bytes total (6 blk / 624 bytes, 4 i2c / 78 bytes) |
| Kernel survived | 100% (101 of 101 cases; serial heartbeat plus SSH probe) |
| Recovered to benign I/O after the fault | 100% (101 of 101), **with qualifications:** 20 of these (all virtio-blk) recovered only after a harness-forced driver restart, and 4 virtio-i2c cases recovered but ran degraded afterwards (see the next rows) |
| Median driver restart time (supervisor) | not measured: the supervisor recorded 0 restart samples |
| Harness-forced driver restarts | 20 (all virtio-blk); median 1396.5 ms, host clock, includes forced-kill and relaunch |
| Degraded after recovery (Patchbay) | 4 of 49 i2c cases (`irq_storm` x3, `used_idx_back` x1); see the report |
| Cold reboots needed to recover | 0 |

Caveats:

- The harness logged one host freeze (`HOST FREEZE gap=377s`, near the end of cycle 5). That cycle therefore contains only one case, and the elapsed time includes the pause. QEMU runs under TCG, so absolute latencies are not representative of KVM or real hardware.
- Findings against QNX-supplied drivers are reported only as category counts; per-case mutator, seed and replay details are kept private pending triage. Replay commands for the Patchbay findings are in the report.
- Cycles 1 to 4 ran each mutator once per device per cycle (seeds 11xxx to 14xxx, i.e. four seeds per mutator); cycle 5 ran one case. The run is a sample, not coverage of the whole fault space.
- Counts come from `scripts/report.py` over the case JSON files; "crash" means the driver PID changed or vanished without the harness restarting it, and "hang" means a fault-phase guest operation exceeded its timeout.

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
