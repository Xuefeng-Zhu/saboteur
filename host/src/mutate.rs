//! Mutators. Benign = no-op. Filled in for the Dec 9-10 milestone.
#[derive(Clone, Debug, Default)]
pub struct Mutator {
    pub name: String,
    pub seed: u64,
}
pub enum Outcome {
    Complete,
    Drop,
}
impl Mutator {
    pub fn benign() -> Self {
        Mutator { name: "benign".into(), seed: 0 }
    }
    pub fn features(&self, base: u64) -> u64 {
        base
    }
    pub fn config_capacity(&mut self, real: u64) -> u64 {
        real
    }
    pub fn on_complete(&mut self, _n: u64, _st: &mut u8, _len: &mut u32, _data: &mut Vec<u8>, _wr: u32) -> Outcome {
        Outcome::Complete
    }
    pub fn used_id(&mut self, head: u16, _qsz: u16) -> u16 {
        head
    }
    pub fn extra_interrupts(&mut self) -> u32 {
        0
    }
}
