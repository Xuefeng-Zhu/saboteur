//! Seeded, replayable virtio-blk mutators. Benign = no-op.
//! Each mutator maps to a virtio 1.2 device-side MUST clause (see docs/rules.md).
use std::fmt::Write as _;

use crate::rng::Rng;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Benign,
    UsedIdxFwd,
    UsedIdxBack,
    UsedLenHuge,
    UsedLenZero,
    UsedIdOob,
    UsedIdDup,
    BadStatus,
    CfgCapacityZero,
    CfgCapacityHuge,
    CfgCapacityFlap,
    FeatDropVersion1,
    FeatExtraBits,
    IrqStorm,
    IrqNone,
    Hang,
    SilentCorrupt,
    WrongCompletion,
    NeedsReset,
}

impl Kind {
    pub fn all() -> &'static [Kind] {
        use Kind::*;
        &[
            Benign,
            UsedIdxFwd,
            UsedIdxBack,
            UsedLenHuge,
            UsedLenZero,
            UsedIdOob,
            UsedIdDup,
            BadStatus,
            CfgCapacityZero,
            CfgCapacityHuge,
            CfgCapacityFlap,
            FeatDropVersion1,
            FeatExtraBits,
            IrqStorm,
            IrqNone,
            Hang,
            SilentCorrupt,
            WrongCompletion,
            NeedsReset,
        ]
    }
    pub fn name(self) -> &'static str {
        use Kind::*;
        match self {
            Benign => "benign",
            UsedIdxFwd => "used_idx_fwd",
            UsedIdxBack => "used_idx_back",
            UsedLenHuge => "used_len_huge",
            UsedLenZero => "used_len_zero",
            UsedIdOob => "used_id_oob",
            UsedIdDup => "used_id_dup",
            BadStatus => "bad_status",
            CfgCapacityZero => "cfg_capacity_zero",
            CfgCapacityHuge => "cfg_capacity_huge",
            CfgCapacityFlap => "cfg_capacity_flap",
            FeatDropVersion1 => "feat_drop_version1",
            FeatExtraBits => "feat_extra_bits",
            IrqStorm => "irq_storm",
            IrqNone => "irq_none",
            Hang => "hang",
            SilentCorrupt => "silent_corrupt",
            WrongCompletion => "wrong_completion",
            NeedsReset => "needs_reset",
        }
    }
    /// virtio 1.2 rule id (see docs/rules.md).
    pub fn rule(self) -> &'static str {
        use Kind::*;
        match self {
            Benign => "-",
            UsedIdxFwd | UsedIdxBack => "R1",
            UsedLenHuge | UsedLenZero => "R2",
            UsedIdOob | UsedIdDup => "R3",
            BadStatus => "R7",
            CfgCapacityZero | CfgCapacityHuge | CfgCapacityFlap => "R4",
            FeatDropVersion1 | FeatExtraBits => "R5",
            IrqStorm | IrqNone => "R6",
            Hang => "R6",
            SilentCorrupt => "R7",
            WrongCompletion => "R7",
            NeedsReset => "R8",
        }
    }
    pub fn desc(self) -> &'static str {
        use Kind::*;
        match self {
            Benign => "correct RAM-backed disk, no mutation",
            UsedIdxFwd => "jump used ring idx forward past real completions",
            UsedIdxBack => "move used ring idx backward",
            UsedLenHuge => "report used.len larger than writable buffer",
            UsedLenZero => "report used.len = 0 on a read",
            UsedIdOob => "used element id >= queue size",
            UsedIdDup => "complete the same descriptor head twice",
            BadStatus => "return an invalid/!=OK virtio-blk status byte",
            CfgCapacityZero => "config capacity = 0",
            CfgCapacityHuge => "config capacity = huge (overflow-ish)",
            CfgCapacityFlap => "config capacity changes on each read",
            FeatDropVersion1 => "do not offer VIRTIO_F_VERSION_1",
            FeatExtraBits => "offer reserved/unknown feature bits",
            IrqStorm => "signal the used queue many times per completion",
            IrqNone => "complete requests but never signal the queue",
            Hang => "accept requests and never complete them",
            SilentCorrupt => "flip bits in returned read data, status still OK",
            WrongCompletion => "swap payloads between two pending requests; complete out of order",
            NeedsReset => "emulate NEEDS_RESET: stop completing after trigger",
        }
    }
    pub fn from_name(s: &str) -> Option<Kind> {
        Kind::all().iter().copied().find(|k| k.name() == s)
    }
}

/// What blk.rs should do with a given completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Complete,
    Drop, // never put on the used ring (hang)
    Hold, // defer completion (wrong_completion first of a pair)
}

/// How to place the used element (lets mutators lie about id/len or go raw).
#[derive(Clone, Copy, Debug)]
pub struct UsedPlan {
    pub id: u16,
    pub len: u32,
    /// bump published used.idx by this delta AFTER writing
    pub idx_delta: i32,
    /// write a duplicate used element for this id as well
    pub dup_id: Option<u16>,
    /// bypass virtio-queue add_used and write the used element raw (needed for OOB ids)
    pub raw: bool,
}

pub struct Mutator {
    pub kind: Kind,
    pub seed: u64,
    pub rate: f64,
    pub after: u64,
    rng: Rng,
    flap: u64,
    tripped: bool, // for needs_reset
    pub mutations: u64,
    last_detail: String,
}

impl Mutator {
    pub fn new(kind: Kind, seed: u64, rate: f64, after: u64) -> Self {
        Mutator {
            kind,
            seed,
            rate,
            after,
            rng: Rng::new(seed),
            flap: 0,
            tripped: false,
            mutations: 0,
            last_detail: String::new(),
        }
    }
    #[allow(dead_code)]
    pub fn benign() -> Self {
        Mutator::new(Kind::Benign, 0, 0.0, 0)
    }
    fn fires(&mut self, req: u64) -> bool {
        if self.kind == Kind::Benign {
            return false;
        }
        // needs_reset stays tripped forever after the first fire
        if self.tripped {
            return true;
        }
        if req <= self.after {
            return false;
        }
        self.rng.f64() < self.rate
    }
    pub fn take_detail(&mut self) -> Option<String> {
        if self.last_detail.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.last_detail))
        }
    }

    // ---- config space ----
    pub fn config_capacity(&mut self, real: u64) -> u64 {
        match self.kind {
            Kind::CfgCapacityZero => 0,
            Kind::CfgCapacityHuge => u64::MAX / 2,
            Kind::CfgCapacityFlap => {
                self.flap += 1;
                if self.flap % 2 == 0 {
                    0
                } else {
                    real.saturating_mul(16)
                }
            }
            _ => real,
        }
    }
    // ---- feature negotiation ----
    pub fn features(&self, base: u64) -> u64 {
        match self.kind {
            Kind::FeatDropVersion1 => base & !(1u64 << 32),
            Kind::FeatExtraBits => base | (1u64 << 40) | (1u64 << 61),
            _ => base,
        }
    }

    // ---- per-request completion decision ----
    /// May mutate status/len/data. Returns (Outcome, UsedPlan).
    pub fn plan(
        &mut self,
        req: u64,
        head: u16,
        qsize: u16,
        status: &mut u8,
        used_len: &mut u32,
        data: &mut [u8],
        wr_total: u32,
    ) -> (Outcome, UsedPlan) {
        let mut plan = UsedPlan {
            id: head,
            len: *used_len,
            idx_delta: 0,
            dup_id: None,
            raw: false,
        };
        // once NEEDS_RESET has tripped, every further request is Drop
        if self.tripped {
            self.mutations += 1;
            self.last_detail = "\"NEEDS_RESET continuing drop\"".into();
            return (Outcome::Drop, plan);
        }
        if !self.fires(req) {
            return (Outcome::Complete, plan);
        }
        self.mutations += 1;
        match self.kind {
            Kind::Hang => {
                self.last_detail = format!("{{\"drop_head\":{head}}}");
                return (Outcome::Drop, plan);
            }
            Kind::NeedsReset => {
                self.tripped = true;
                self.last_detail =
                    "\"NEEDS_RESET emulated: dropping all further completions\"".into();
                return (Outcome::Drop, plan);
            }
            Kind::UsedIdxFwd => {
                plan.idx_delta = self.rng.range(1, qsize as u64) as i32;
                plan.raw = true;
            }
            Kind::UsedIdxBack => {
                plan.idx_delta = -(self.rng.range(1, qsize as u64) as i32);
                plan.raw = true;
            }
            Kind::UsedLenHuge => {
                plan.len = wr_total.saturating_add(4096).max(1 << 20);
                *used_len = plan.len;
            }
            Kind::UsedLenZero => {
                plan.len = 0;
                *used_len = 0;
            }
            Kind::UsedIdOob => {
                plan.id = qsize.saturating_add(self.rng.range(1, 64) as u16);
                plan.raw = true;
            }
            Kind::UsedIdDup => {
                plan.dup_id = Some(head);
                plan.raw = true;
            }
            Kind::BadStatus => {
                *status = self.rng.range(3, 256) as u8;
            }
            Kind::SilentCorrupt => {
                if data.is_empty() {
                    // writes/flushes have no payload to corrupt; do not count
                    self.mutations -= 1;
                    self.last_detail.clear();
                    return (Outcome::Complete, plan);
                }
                let flips = self.rng.range(1, 9);
                for _ in 0..flips {
                    let byte = self.rng.below(data.len() as u64) as usize;
                    let bit = self.rng.below(8) as u32;
                    data[byte] ^= 1 << bit;
                }
                self.last_detail = format!("{{\"flips\":{flips}}}");
            }
            Kind::WrongCompletion => {
                self.last_detail = format!("{{\"hold_head\":{head}}}");
                return (Outcome::Hold, plan);
            }
            Kind::IrqStorm | Kind::IrqNone => {} // handled via extra_interrupts
            Kind::CfgCapacityZero
            | Kind::CfgCapacityHuge
            | Kind::CfgCapacityFlap
            | Kind::FeatDropVersion1
            | Kind::FeatExtraBits
            | Kind::Benign => {}
        }
        if self.last_detail.is_empty() {
            let _ = write!(
                &mut self.last_detail,
                "{{\"head\":{head},\"id\":{},\"len\":{},\"idx_delta\":{},\"status\":{}}}",
                plan.id, plan.len, plan.idx_delta, *status
            );
        }
        (Outcome::Complete, plan)
    }

    /// Returns (should_signal, extra_signals_beyond_first).
    pub fn extra_interrupts(&mut self, mutated: bool) -> (bool, u32) {
        if !mutated {
            return (true, 0);
        }
        match self.kind {
            Kind::IrqStorm => (true, self.rng.range(100, 1000) as u32),
            Kind::IrqNone => (false, 0),
            _ => (true, 0),
        }
    }

    #[allow(dead_code)]
    pub fn reset_rng(&mut self) {
        self.rng = Rng::new(self.seed);
        self.flap = 0;
        self.tripped = false;
        self.mutations = 0;
        self.last_detail.clear();
    }
}

pub fn list_table() -> String {
    let mut s = String::new();
    writeln!(s, "{:<20} {:<6} {}", "MUTATOR", "RULE", "DESCRIPTION").ok();
    for k in Kind::all() {
        writeln!(s, "{:<20} {:<6} {}", k.name(), k.rule(), k.desc()).ok();
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use vm_memory::{Bytes, GuestAddress, GuestMemoryMmap};

    #[test]
    fn replay_same_seed_same_events() {
        fn run(seed: u64) -> Vec<String> {
            let mut m = Mutator::new(Kind::SilentCorrupt, seed, 1.0, 0);
            let mut out = Vec::new();
            for req in 1..=8u64 {
                let mut status = 0u8;
                let mut len = 65u32;
                let mut data = vec![0u8; 64];
                let (o, p) = m.plan(req, 3, 64, &mut status, &mut len, &mut data, 65);
                out.push(format!("{o:?}|{status}|{len}|{:02x?}|{}", &data[..4], p.len));
            }
            out
        }
        assert_eq!(run(42), run(42));
        assert_ne!(run(42), run(43));
    }

    #[test]
    fn config_capacity_mutators() {
        let mut z = Mutator::new(Kind::CfgCapacityZero, 1, 1.0, 0);
        assert_eq!(z.config_capacity(128), 0);
        let mut h = Mutator::new(Kind::CfgCapacityHuge, 1, 1.0, 0);
        assert_eq!(h.config_capacity(128), u64::MAX / 2);
        let mut f = Mutator::new(Kind::CfgCapacityFlap, 1, 1.0, 0);
        let a = f.config_capacity(10);
        let b = f.config_capacity(10);
        assert_ne!(a, b);
    }

    #[test]
    fn used_len_and_status() {
        let mut m = Mutator::new(Kind::UsedLenHuge, 7, 1.0, 0);
        let mut st = 0u8;
        let mut len = 65u32;
        let mut data = vec![];
        let (_, p) = m.plan(1, 1, 64, &mut st, &mut len, &mut data, 65);
        assert!(p.len > 65);

        let mut m = Mutator::new(Kind::UsedLenZero, 7, 1.0, 0);
        let mut len = 65u32;
        let (_, p) = m.plan(1, 1, 64, &mut st, &mut len, &mut data, 65);
        assert_eq!(p.len, 0);

        let mut m = Mutator::new(Kind::BadStatus, 9, 1.0, 0);
        let mut st = 0u8;
        let mut len = 1u32;
        let _ = m.plan(1, 1, 64, &mut st, &mut len, &mut data, 1);
        assert!(st >= 3);
    }

    #[test]
    fn needs_reset_keeps_dropping() {
        let mut m = Mutator::new(Kind::NeedsReset, 1, 1.0, 0);
        let mut st = 0u8;
        let mut len = 1u32;
        let mut data = vec![];
        assert_eq!(
            m.plan(1, 1, 64, &mut st, &mut len, &mut data, 1).0,
            Outcome::Drop
        );
        assert_eq!(
            m.plan(2, 2, 64, &mut st, &mut len, &mut data, 1).0,
            Outcome::Drop
        );
        assert!(m.mutations >= 2);
    }

    #[test]
    fn hang_drops() {
        let mut m = Mutator::new(Kind::Hang, 1, 1.0, 0);
        let mut st = 0u8;
        let mut len = 1u32;
        let mut data = vec![];
        assert_eq!(
            m.plan(1, 5, 64, &mut st, &mut len, &mut data, 1).0,
            Outcome::Drop
        );
    }

    #[test]
    fn after_skips_early_requests() {
        let mut m = Mutator::new(Kind::Hang, 1, 1.0, 3);
        let mut st = 0u8;
        let mut len = 1u32;
        let mut data = vec![];
        assert_eq!(
            m.plan(1, 1, 64, &mut st, &mut len, &mut data, 1).0,
            Outcome::Complete
        );
        assert_eq!(
            m.plan(3, 1, 64, &mut st, &mut len, &mut data, 1).0,
            Outcome::Complete
        );
        assert_eq!(
            m.plan(4, 1, 64, &mut st, &mut len, &mut data, 1).0,
            Outcome::Drop
        );
    }

    #[test]
    fn features_mutators() {
        let base = 1u64 << 32;
        assert_eq!(
            Mutator::new(Kind::FeatDropVersion1, 0, 0., 0).features(base),
            0
        );
        assert_ne!(
            Mutator::new(Kind::FeatExtraBits, 0, 0., 0).features(base) & (1 << 40),
            0
        );
    }

    #[test]
    fn raw_used_ring_writer() {
        // mirrors the layout helpers in blk.rs
        const USED_RING_HEADER: u64 = 4;
        const USED_ELEM_SIZE: u64 = 8;
        let mem = GuestMemoryMmap::<()>::from_ranges(&[(GuestAddress(0), 0x1000)]).unwrap();
        let used_ring = 0x100u64;
        let size = 8u16;
        let counter = 3u16;
        let id = 99u32;
        let len = 0xabcdu32;
        let slot = (counter % size) as u64;
        let addr = used_ring + USED_RING_HEADER + slot * USED_ELEM_SIZE;
        mem.write_slice(&id.to_le_bytes(), GuestAddress(addr)).unwrap();
        mem.write_slice(&len.to_le_bytes(), GuestAddress(addr + 4))
            .unwrap();
        mem.write_slice(&7u16.to_le_bytes(), GuestAddress(used_ring + 2))
            .unwrap();
        let mut buf = [0u8; 8];
        mem.read_slice(&mut buf, GuestAddress(addr)).unwrap();
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), id);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), len);
        let mut idx = [0u8; 2];
        mem.read_slice(&mut idx, GuestAddress(used_ring + 2)).unwrap();
        assert_eq!(u16::from_le_bytes(idx), 7);
    }

    #[test]
    fn list_contains_all() {
        let t = list_table();
        for k in Kind::all() {
            assert!(t.contains(k.name()), "missing {}", k.name());
        }
    }

    #[test]
    fn wrong_completion_holds() {
        let mut m = Mutator::new(Kind::WrongCompletion, 1, 1.0, 0);
        let mut st = 0u8;
        let mut len = 65u32;
        let mut data = vec![1u8; 64];
        assert_eq!(
            m.plan(1, 3, 64, &mut st, &mut len, &mut data, 65).0,
            Outcome::Hold
        );
        assert!(m.mutations >= 1);
    }

    #[test]
    fn silent_corrupt_replay_identical_flips() {
        fn flips(seed: u64) -> Vec<Vec<u8>> {
            let mut m = Mutator::new(Kind::SilentCorrupt, seed, 1.0, 0);
            let mut out = Vec::new();
            for req in 1..=5u64 {
                let mut st = 0u8;
                let mut len = 65u32;
                let mut data = vec![0u8; 64];
                let _ = m.plan(req, 1, 64, &mut st, &mut len, &mut data, 65);
                out.push(data);
            }
            out
        }
        assert_eq!(flips(123), flips(123));
        assert_ne!(flips(123), flips(124));
    }

}
