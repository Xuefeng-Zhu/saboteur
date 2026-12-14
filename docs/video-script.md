# Saboteur video script

Runtime 2:45. Screen captures come from `scripts/demo.sh` and the long-run report. Not recorded yet.

| Time | On screen | Voice-over |
|---|---|---|
| 0:00–0:15 | Show a virtio request and its completion. Highlight the completion ID and status byte. | A virtio driver expects its device to return valid completions. A bad ID can disrupt the queue. A successful status can send corrupted data straight to the application. Saboteur lets us test those cases against QNX drivers locally. |
| 0:15–0:40 | Show the README architecture diagram. Follow the I2C path from the control socket through the backend and QEMU to Patchbay. Point to the serial heartbeat. | The Rust backend listens on a Unix socket. QEMU connects over vhost-user and shares guest memory through a memfd. The QNX guest runs the driver and a separate workload that checks the bytes it reads. We track driver liveness by PID and check the kernel with an independent serial heartbeat and an SSH probe. |
| 0:40–1:45 | Run `scripts/demo.sh`. Show a benign Patchbay I2C write and read-back, then a seeded silent-corruption session. Cut to the event log and guest byte comparison, then show the benign recovery iteration. | First, the guest writes a pattern to the emulated EEPROM and reads it back. The iteration passes. Now the backend flips bits in selected read responses while reporting success. The guest workload compares the bytes with the pattern it wrote and reports the mismatches. The event log shows which requests the backend changed. Back in benign mode, the workload completes another iteration. |
| 1:45–2:10 | Open the generated HTML report. Show per-device categories and the Patchbay case evidence. | The report summarizes crashes, hangs, silent corruption, and kernel survival. For the Patchbay case, we can inspect the workload log and the backend events together. In public mode, findings against QNX-supplied drivers are reported as category counts; details are kept private pending triage. |
| 2:10–2:25 | Show the measured containment summary once inserted below. | Check three outcomes separately. Did the kernel keep responding? Did the driver retain its process ID? Did benign I/O resume after we stopped injecting faults? |
| 2:25–2:40 | Show the codelab, the image snippet, and the workload tags. | To test your own driver, add it to the guest image and choose the matching device personality. Start the backend before QEMU. Run a workload that checks returned data and logs its progress. |
| 2:40–2:45 | End on the Saboteur repository and codelab path. | Start with a benign run, then record what changes under fault injection. |

Measured containment summary (from `results/longrun-20261207b`, 62 min 49 s on QEMU TCG): 101 fault cases, 100% kernel survival, 100% recovery to benign I/O (20 of those cases, all virtio-blk, needed a harness-forced driver restart, and 4 virtio-i2c cases ran degraded after recovery), 3 driver crashes (all against a QNX-supplied driver, shown as a count only), 18 hangs, 10 silent-corruption cases (702 corrupt bytes). Median supervisor restart time: not measured (0 samples); harness-forced restart median 1396.5 ms. One 377 s host freeze occurred during the run.

Voice-over word count 267.
