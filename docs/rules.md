# Virtio 1.2 device-side rules broken by Saboteur mutators

Source: [Virtio 1.2](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html)
(OASIS Standard). Rule ids are Saboteur-local; section numbers marked `(verify)`
were transcribed from the published HTML and should be double-checked against
the PDF before a public release. Every mutator maps to at least one rule.

How this table was built: an LLM was given the virtio 1.2 device-side MUST
clauses for split virtqueues, config space, feature negotiation, device
status/reset and virtio-blk, asked to paraphrase the normative requirement and
map each Saboteur mutator to the clause it violates. The resulting mapping was
then reviewed by hand against the cited sections.

| Id | Spec section | Device MUST (paraphrase) | Mutators that break it |
|----|--------------|--------------------------|------------------------|
| R1 | 2.7.8 Used Buffer Notification / used ring `(verify)` | Device MUST write used ring entries for buffers it has used and MUST advance `used.idx` by exactly the number of new used elements. | `used_idx_fwd`, `used_idx_back` |
| R2 | 2.7.8 used element `len` `(verify)` | Device MUST set `used.ring[i].len` to the number of bytes written into the buffer. | `used_len_huge`, `used_len_zero` |
| R3 | 2.7.8 used element `id` `(verify)` | Device MUST set `used.ring[i].id` to the head index of the descriptor chain the device has finished, and MUST NOT reuse an id that was never offered. | `used_id_oob`, `used_id_dup` |
| R4 | 5.2.4 / 5.2.6 virtio-blk config `capacity` `(verify)` | Device MUST expose a truthful, stable capacity (in 512-byte sectors) in config space for the lifetime of the device (absent a documented resize). | `cfg_capacity_zero`, `cfg_capacity_huge`, `cfg_capacity_flap` |
| R5 | 2.2 Feature Bits / 6 Reserved Feature Bits `(verify)` | Device MUST only offer feature bits it implements; reserved/unknown bits MUST NOT be offered. Device SHOULD offer `VIRTIO_F_VERSION_1` when speaking modern virtio. | `feat_drop_version1`, `feat_extra_bits` |
| R6 | 2.7.10 / 2.7.21 Used Buffer Notification `(verify)` | Device MUST notify the driver when it has used buffers (subject to event-idx suppression) and MUST NOT flood notifications without cause. Completing without notifying (when required) and never completing both violate the contract. | `irq_storm`, `irq_none`, `hang` |
| R7 | 5.2.6.1 Device Operation / status byte `(verify)` | Device MUST write a valid status (`VIRTIO_BLK_S_OK` / `IOERR` / `UNSUPP`) and MUST return correct data for successful reads. Completions MUST correspond to the offered buffers (no swapped payloads / wrong order with another request's data). | `bad_status`, `silent_corrupt`, `wrong_completion` |
| R8 | 2.1.2 Device Status Field — `DEVICE_NEEDS_RESET` `(verify)` | When the device encounters an unrecoverable error it MUST set `DEVICE_NEEDS_RESET` and SHOULD stop normal processing until the driver resets it. Saboteur emulates this over vhost-user by dropping further completions (vhost-user cannot poke device status directly); limitation documented. | `needs_reset` |

## Limitations

* `needs_reset` cannot set the real PCI/MMIO device-status bit through
  vhost-user; it stops completing I/O and logs `NEEDS_RESET emulated`.
* Feature-bit mutators may be filtered by QEMU before the guest sees them.
* `wrong_completion` holds one completion then swaps payloads with the next
  request and completes the newer head first (out of order).

## virtio-i2c personality (5.19)

The same mutator engine drives `saboteur --device i2c`. Mapping for the modes measured on Dec 11:
`hang` -> R6 (device must complete/notify used buffers), `used_id_oob` -> R3, `silent_corrupt` -> R7
generalised: virtio 1.2 5.19.4 `(verify)` says the device fills the read buffer with the data read from the
target and sets `status` to `VIRTIO_I2C_MSG_OK` only on success; returning altered bytes with OK breaks it.
`wrong_completion` (Hold) is blk-only; on i2c it completes normally. Config/capacity mutators do not apply
(virtio-i2c has no config space used by Patchbay).
