# Virtio 1.2 device-side rules that Saboteur's mutators break

Source: [Virtio 1.2, Committee Specification 01](https://docs.oasis-open.org/virtio/virtio/v1.2/cs01/virtio-v1.2-cs01.html)
(OASIS). Section numbers and quotations below were checked against the text of that document on 2026-12-07.
Rule ids are local to Saboteur; `host/src/mutate.rs` (`Kind::rule`) uses the same ids.

**Strength** says how firmly the spec forbids the behaviour:
`MUST` means a normative device MUST/MUST NOT clause is broken. `SHOULD` means a SHOULD clause is broken.
`definition` means the behaviour contradicts the definition of a field, but no MUST sentence covers it.
`edge` means the behaviour is allowed by the spec but hostile, so a robust driver still has to cope with it.

| Id | Spec section | What the spec says (quote or close paraphrase) | Strength | Mutators |
|----|--------------|-----------------------------------------------|----------|----------|
| R1 | 2.7.8 The Virtqueue Used Ring | "idx field indicates where the device would put the next descriptor entry in the ring (modulo the queue size). This starts at 0, and increases." | definition | `used_idx_fwd`, `used_idx_back` |
| R2 | 2.7.8.2 Device Requirements: The Virtqueue Used Ring | "The device MUST write at least len bytes to descriptor ... prior to updating the used idx." | MUST (`used_len_huge`); edge (`used_len_zero`: the spec allows `len` to underestimate, so 0 is legal, but then the driver may not trust the status byte) | `used_len_huge`, `used_len_zero` |
| R3 | 2.7.8 The Virtqueue Used Ring | "id indicates the head entry of the descriptor chain describing the buffer (this matches an entry placed in the available ring by the guest earlier)" | definition | `used_id_oob`, `used_id_dup` |
| R4 | 2.5 Device Configuration Space, 5.2.4 | Configuration space is "used for rarely-changing or initialization-time parameters"; "The capacity of the device (expressed in 512-byte sectors) is always present." A change must be visible through the generation count (2.5). | definition | `cfg_capacity_zero`, `cfg_capacity_huge`, `cfg_capacity_flap` |
| R5 | 6.2 Device Requirements: Reserved Feature Bits; 2.2.2 | "A device MUST offer VIRTIO_F_VERSION_1." 2.2.2: "The device MUST NOT offer a feature which requires another feature which was not offered." | MUST (`feat_drop_version1`); edge (`feat_extra_bits`: offering unknown bits is not forbidden, and the driver must not accept them) | `feat_drop_version1`, `feat_extra_bits` |
| R6 | 2.7.7.2 Device Requirements: Used Buffer Notification Suppression | Without EVENT_IDX: "If flags is 0, the device MUST send a notification." | MUST (`irq_none`, and `hang` once the device has stopped using buffers); edge (`irq_storm`: extra notifications are not forbidden) | `irq_none`, `irq_storm`, `hang` |
| R7 | 5.2.6 Device Operation (virtio-blk) | "The final status byte is written by the device: either VIRTIO_BLK_S_OK for success, VIRTIO_BLK_S_IOERR ... or VIRTIO_BLK_S_UNSUPP". A completion reporting OK must carry the data that was read, for the request whose head it names. | definition | `bad_status`, `silent_corrupt`, `wrong_completion` |
| R8 | 2.1.2 Device Requirements: Device Status Field | "The device SHOULD set DEVICE_NEEDS_RESET when it enters an error state that a reset is needed. If DRIVER_OK is set, after it sets DEVICE_NEEDS_RESET, the device MUST send a device configuration change notification." | SHOULD/MUST (emulated, see limitations) | `needs_reset` |
| R9 | 5.16.6.4 Device Requirements: Device Operation (virtio-i2c) | "A device MUST place one I2C segment of the 'length of buf', for the read request, into the buf according the driver's request." Status per 5.16.6.2. | MUST (`silent_corrupt` on i2c returns other bytes with MSG_OK); definition (`bad_status`: a status that is neither OK nor ERR) | i2c `silent_corrupt`, `bad_status` |

On the i2c personality, `hang`, `used_*` and `irq_*` map to R1 to R3 and R6, the same as on blk.
`wrong_completion` (hold and swap) exists only on blk; on i2c it completes normally.
Config and capacity mutators do not apply to i2c, which has no configuration fields (5.16.4).

## How the table was built (LLM-assisted, then checked against the text)

1. **Draft (Dec 9).** The agent building Saboteur (an LLM) drafted R1 to R8 from its own knowledge of virtio
   while it designed the mutators. Each row paraphrased a device-side "MUST" and named the mutators that
   break it. Every section number was marked `(verify)` because none had been checked yet. The draft
   was useful for coverage: it suggested `wrong_completion` and `needs_reset`, which were not in the first
   mutator list.
2. **Extraction (Dec 12, `scripts/extract-device-requirements.sh`).** The agent downloaded the cs01 HTML, converted it to text, and pulled every
   numbered heading containing `Device Requirements:` (123 unique headings). It then read the clauses that matter for
   split virtqueues (2.7.7.2, 2.7.8, 2.7.8.2), device status (2.1.2), features (2.2.2, 6.2), configuration
   space (2.5) and the two devices under test (5.2.4/5.2.6 blk, 5.16.6.x i2c).
3. **Correction.** Comparing the draft with the quoted text changed these things:
   * R2: the draft said the device MUST set `len` to exactly the bytes written. The spec says the device
     must write **at least** `len` bytes, and that underestimating is allowed (2.7.8.2 note). So
     `used_len_huge` breaks a MUST, and `used_len_zero` is a legal but hostile edge case.
   * R1 and R3 come from the definitions of `idx` and `id`, not from MUST sentences. They are now labelled `definition`.
   * R4: there is no MUST that the capacity be "truthful and stable". It is labelled `definition` (2.5 and 5.2.4).
   * R5: `feat_extra_bits` is not forbidden by the spec. Only `feat_drop_version1` breaks the MUST in 6.2.
   * R6: the draft also said the device "MUST NOT flood notifications". No such clause exists, so `irq_storm` is `edge`.
   * Section numbers: the draft cited 2.7.10 and 2.7.21. The right ones are 2.7.7.2 and 2.7.8. The i2c section
     is 5.16 in cs01. The Dec 11 note had cited 5.19, which is the PMEM device in the csd01 draft.
4. **Human review.** Pending: the owner has not reviewed this table yet.

The lesson for the codelab: an LLM is good at proposing hostile behaviours and a first mapping, but its
section numbers and the strength it claims for each clause have to be checked against the spec text. A
grep over the `Device Requirements:` headings is a cheap way to do that check.

## Limitations

* `needs_reset` cannot set the real PCI device-status bit through vhost-user. It stops completing
  requests and logs `NEEDS_RESET emulated`.
* QEMU reads feature bits from the backend when the vhost-user session connects. Feature mutators
  therefore need a cold boot per case.
* Config mutators: a dry run showed no effect on guest I/O when the mutator was set on a running session.
  QEMU appears to cache vhost-user-blk config (unverified). These cases also need a cold boot each,
  and they are not cycled in the long run.
* `wrong_completion` holds one completion, then swaps payloads with the next request and completes the
  newer head first (out of order).
