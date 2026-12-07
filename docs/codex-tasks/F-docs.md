# Codex task F: README, codelab, video script, architecture diagram (docs only)

Saboteur is a local QA harness for the QNX Global Hackathon (Low-level Software): an emulated virtio
device (vhost-user, Rust, rust-vmm) that returns spec-violating responses so developers can confirm QNX 8.0
drivers recover and the microkernel stays up. Read these first and use ONLY facts found in them:
host/src/*.rs, host/Cargo.toml, guest/*.c, guest/*.sh, guest/mkqnximage/snippets/*, scripts/*.sh,
scripts/report.py, docs/rules.md, results/dec8-benign-blk.txt, the early virtio-blk
session notes (kept privately), results/dec11-i2c-benign.txt, results/dec11-i2c-faults.txt, LICENSE.

Hard rules:
- Never invent numbers. Where long-run results belong, write exactly the marker line
  `<!-- LONGRUN-RESULTS -->` (the orchestrator fills it from measured data). Short-session numbers may be
  quoted only for virtio-i2c (results/dec11-i2c-*.txt) and the virtio-blk silent-corruption run.
- Do NOT describe devb-virtio (QNX-supplied driver) per-mutator outcomes, seeds or replay commands
  anywhere in public docs. For devb-virtio say only: "findings against QNX-supplied drivers are reported
  as category counts; details are kept private pending triage" (scripts/report.py public mode).
- Mark anything not demonstrated in results/ as "(unverified)". KVM is not used: the VM runs under
  QEMU TCG because nested KVM hangs on the dev box; say so.
- No marketing fluff, no emoji. Plain technical English.

## README.md
Sections: one-line pitch; Why it matters (drivers trust hardware; Linux virtio hardening for
confidential computing; ISO/SAE 21434 expects robustness testing of interfaces; on QNX drivers are
user-space processes so a bad device should only take down the driver, never the kernel; Saboteur
measures that); What it does (device personalities blk + i2c, mutator table from `saboteur --list-mutators`
output style - list names + rule ids from host/src/mutate.rs, oracles, report); Architecture as a mermaid
flowchart (host: saboteur backend(s), control socket, event log, longrun/i2c-session scripts, report.py;
QEMU: vhost-user-blk-pci / vhost-user-i2c-pci, memfd shared memory; QNX 8.0 guest: devb-virtio,
Patchbay i2c-virtio, sab_raw_io, sab_i2c_workload, supervisor, serial heartbeat); Tested with (QNX SDP 8.0,
x86_64 QEMU 10.0.13 TCG, qcc -Vgcc_ntox86_64, Rust stable, Patchbay bd2ffcd); Build and run (exact
commands from scripts: build host `cargo build --release` in host/, guest tools qcc lines, fetch-patchbay,
scripts/guest.sh build, scripts/backends.sh start, scripts/guest.sh start, scripts/longrun.sh, scripts/report.py,
scripts/demo.sh); Results (`<!-- LONGRUN-RESULTS -->` then the i2c short-session table from
results/dec11-i2c-faults.txt); Limitations (from docs/rules.md + known: feature/config mutators need cold boot
per case, backend does not recreate its socket after a session ends, supervisor restart_ms has 1 s resolution,
TCG timing not representative); Third-party (Patchbay MIT, rust-vmm crates Apache-2.0/BSD); License Apache-2.0.

## docs/codelab.md
Step-by-step "Point Saboteur at your own QNX virtio driver": prerequisites; build; pick or add a device
personality (show how i2c.rs plugs into main.rs `--device` and the Controlled trait; minimal skeleton of a
new personality calling Mutator::plan); add your driver to the image (system_files.custom pattern);
add QEMU args (qemu_options.custom, note: vhost-user-i2c chardev without reconnect; start backend before
QEMU); write a guest workload that prints the SAB tags (list the tags and meaning); run a seeded session via
the control socket (SET/STATS/LIST protocol); read oracles; replay a finding by seed; generate the report.
Each step: command + expected output shape. Mark steps you could not run as (unverified).

## docs/video-script.md
Under 3 minutes total: a timed shot list (timestamps, what is on screen, voice-over text). Total VO must
be <= 380 words. Show: problem (15 s), architecture (25 s), live demo of scripts/demo.sh (60-75 s),
report page (25 s), containment results placeholder `<!-- LONGRUN-RESULTS -->` (15 s), how to use on your
driver (15 s), close. Add a word count line at the end.

Acceptance (run yourself): `python3 - <<'X'` script that checks: README.md, docs/codelab.md,
docs/video-script.md exist; README contains "```mermaid" and "<!-- LONGRUN-RESULTS -->"; video VO word count
<= 380; no file mentions a devb-virtio seed number. Print the checks. Do not edit code, results/, or run QEMU.
Leave tree dirty.
