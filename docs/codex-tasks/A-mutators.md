# Codex task A: seeded, replayable virtio-blk mutators (Rust host backend)

Repo: /workspace/saboteur (git, local only; NEVER add remotes or push). Rust crate in host/ (binary `saboteur`).
Context: Saboteur is a hostile vhost-user virtio device used to test QNX 8.0 drivers (devb-virtio) running in QEMU.
host/src/blk.rs already implements a WORKING benign RAM-backed vhost-user-blk backend using rust-vmm crates
(vhost-user-backend 0.24.1, virtio-queue 0.18, vm-memory 0.18) — it is verified end to end with QNX; do not break the benign path.
host/src/mutate.rs is a no-op stub with hooks called from blk.rs. Do NOT add new crates (offline; use only what's in Cargo.lock + std).

## Implement
1. Deterministic PRNG in host/src/rng.rs (splitmix64 seeding + xoshiro256** or similar). Everything random MUST derive from one u64 seed so
   `saboteur --mutator X --seed N` replays exactly the same mutation decisions for the same request sequence.
2. Mutator enum + registry in host/src/mutate.rs. Each mutator: name, the virtio 1.2 rule id it violates (see 4), and a probability/trigger
   policy (e.g. `--rate` per-request probability default 0.05, plus `--after N` start after N good requests so the driver can attach).
   Mutators (all virtio-blk, split virtqueue):
   - used_idx_fwd / used_idx_back: after a completion, write used->idx forward by k (1..qsize) or backwards (raw u16 write to used ring
     addr+2; get address from the queue's used_ring()); 
   - used_len_huge / used_len_zero: used.len > total writable bytes, or 0 on a read
   - used_id_oob: used element id >= queue size; used_id_dup: complete the same head id twice (add the duplicate even if never re-offered).
     virtio-queue's add_used rejects out-of-range ids, so write the used element + idx raw into guest memory yourself (helper in blk.rs).
   - bad_status: status byte random in 3..=255 (or IOERR on success path); wrong_completion: complete requests in shuffled order or
     swap data between two pending requests while reporting OK
   - cfg_capacity_zero / cfg_capacity_huge / cfg_capacity_flap (capacity returned by get_config changes on each read)
   - feat_drop_version1 / feat_extra_bits (offer reserved/unknown feature bits) (note: QEMU may filter; just implement)
   - irq_storm: signal used queue 100..1000 times per completion; irq_none: complete but never signal
   - hang: never complete selected requests (Outcome::Drop)
   - silent_corrupt: flip 1..8 random bits in returned READ data but keep status OK and correct len
   - needs_reset: mark that the device needs reset (vhost-user cannot set status directly: implement as stopping processing — drop all further
     requests — and log "NEEDS_RESET emulated"; document the limitation)
3. CLI (clap, in main.rs): --mutator <name|benign> --seed <u64> --rate <f64> --after <u64> --list-mutators (prints table name/rule/description),
   --event-log <path>: append one JSON line per mutation applied: {"req":n,"mutator":..,"seed":..,"detail":..}. Also a control socket
   --control <path> (unix datagram or stream, line protocol): `SET <mutator> <seed> <rate> <after>` swaps the active mutator+RNG at runtime
   (resets request counter), `STATS` returns JSON {reqs, mutations, mutator, seed}. This lets a harness run many cases without
   reconnecting QEMU.
4. docs/rules.md: table of virtio 1.2 (https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html) DEVICE-side normative MUST
   clauses relevant to split virtqueues, config space, feature negotiation, device status/reset and virtio-blk (cite section numbers,
   e.g. 2.7.8 "used ring", 2.1.2 device status NEEDS_RESET, 2.4.x config generation, 5.2.6 blk device requirements), each with an id
   R1..Rn, a short quote/paraphrase, and the mutator(s) that break it. Every mutator must map to >=1 rule. Mark any section numbers
   you are not certain of with "(verify)".
5. Unit tests (cargo test) for: RNG determinism (same seed => same sequence), mutator decision replay (same seed + same request numbers
   => identical event log), config capacity mutators, used_len/status mutators, and the raw used-ring writer using a
   vm-memory GuestMemoryMmap in the test.

## Acceptance (run these yourself and iterate until they pass before finishing)
- cd host && cargo build --release && cargo test --release   (zero errors; fix warnings where reasonable)
- ./host/target/release/saboteur --list-mutators  prints every mutator with its rule id
- benign default behaviour unchanged (no mutator => no mutation events)
Do not run QEMU (the orchestrator does end-to-end runs). Keep code readable; small focused commits are done by the orchestrator, so just leave the working tree changed.
Finish with a short summary of files changed and how each mutator is implemented.
