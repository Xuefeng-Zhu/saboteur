//! virtio-i2c personality (vhost-user-i2c, virtio 1.2 section 5.19).
//! Benign path: a simulated 24C02-style EEPROM at 7-bit address 0x50 (256 bytes, 1-byte word
//! address, auto-increment, wraps). Every other address answers VIRTIO_I2C_MSG_ERR (a NAK).
//! The seeded mutators from mutate.rs are applied to each completion exactly as for virtio-blk.
use std::fs::File;
use std::io::{self, Result as IoResult, Write as _};
use std::sync::{Arc, Mutex};

use log::{debug, info};
use vhost::vhost_user::message::{VhostUserProtocolFeatures, VhostUserVirtioFeatures};
use vhost_user_backend::{VhostUserBackend, VringRwLock, VringT};
use virtio_queue::{QueueOwnedT, QueueT};
use vm_memory::{GuestAddressSpace, GuestMemoryAtomic, GuestMemoryMmap};
use vmm_sys_util::epoll::EventSet;

use crate::blk::{gather, place_used, write_status_and_data, Req};
use crate::mutate::{Mutator, Outcome};

const VIRTIO_F_VERSION_1: u64 = 1 << 32;
const VIRTIO_I2C_F_ZERO_LENGTH_REQUEST: u64 = 1 << 0;
pub const FLAGS_FAIL_NEXT: u32 = 1 << 0;
pub const FLAGS_M_RD: u32 = 1 << 1;
pub const MSG_OK: u8 = 0;
pub const MSG_ERR: u8 = 1;
pub const EEPROM_ADDR: u16 = 0x50;
const OUT_HDR: usize = 8;

type GM = GuestMemoryAtomic<GuestMemoryMmap<()>>;

/// Simulated 24C02-style EEPROM.
pub struct Eeprom {
    pub mem: [u8; 256],
    pub ptr: u8,
}

impl Eeprom {
    pub fn new() -> Self {
        Eeprom { mem: [0xFF; 256], ptr: 0 }
    }
    /// Write transfer: first byte sets the word address, the rest are stored with auto-increment.
    pub fn write(&mut self, data: &[u8]) {
        if let Some((&reg, rest)) = data.split_first() {
            self.ptr = reg;
            for &b in rest {
                self.mem[self.ptr as usize] = b;
                self.ptr = self.ptr.wrapping_add(1);
            }
        }
    }
    /// Read transfer: bytes from the current word address, auto-increment.
    pub fn read(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.mem[self.ptr as usize]);
            self.ptr = self.ptr.wrapping_add(1);
        }
        v
    }
}

pub struct I2cState {
    pub eeprom: Eeprom,
    pub mem: Option<GM>,
    pub mutator: Mutator,
    pub reqs: u64,
    pub naks: u64,
    pub event_log: Option<File>,
    /// a request with FAIL_NEXT failed: fail the rest of the transaction
    fail_rest: bool,
}

impl I2cState {
    fn log_event(&mut self, detail: &str) {
        if let Some(f) = self.event_log.as_mut() {
            let line = format!(
                "{{\"dev\":\"i2c\",\"req\":{},\"mutator\":\"{}\",\"seed\":{},\"detail\":{}}}\n",
                self.reqs,
                self.mutator.kind.name(),
                self.mutator.seed,
                detail
            );
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
    pub fn set_mutator(&mut self, m: Mutator) {
        self.mutator = m;
        self.reqs = 0;
    }
    pub fn stats_json(&self) -> String {
        format!(
            "{{\"dev\":\"i2c\",\"reqs\":{},\"naks\":{},\"mutations\":{},\"mutator\":\"{}\",\"seed\":{}}}",
            self.reqs,
            self.naks,
            self.mutator.mutations,
            self.mutator.kind.name(),
            self.mutator.seed
        )
    }

    /// Execute one virtio-i2c request. Returns (status, used_len, data to write before status).
    /// `rd` is the device-readable part (out_hdr + write data); `wr_total` the writable length
    /// (read data + 1 status byte).
    pub fn execute(&mut self, rd: &[u8], wr_total: u32) -> (u8, u32, Vec<u8>) {
        if rd.len() < OUT_HDR || wr_total == 0 {
            return (MSG_ERR, wr_total.min(1), vec![]);
        }
        let addr = u16::from_le_bytes([rd[0], rd[1]]) >> 1;
        let flags = u32::from_le_bytes(rd[4..8].try_into().unwrap());
        let read = flags & FLAGS_M_RD != 0;
        let rlen = (wr_total - 1) as usize;
        let fail = |st: &mut Self| {
            st.naks += 1;
            st.fail_rest = flags & FLAGS_FAIL_NEXT != 0;
            (MSG_ERR, wr_total, vec![0u8; if read { rlen } else { 0 }])
        };
        if self.fail_rest {
            return fail(self);
        }
        if addr != EEPROM_ADDR {
            return fail(self);
        }
        self.fail_rest = false;
        if read {
            let d = self.eeprom.read(rlen);
            (MSG_OK, wr_total, d)
        } else {
            self.eeprom.write(&rd[OUT_HDR..]);
            (MSG_OK, wr_total, vec![])
        }
    }
}

pub struct I2cBackend {
    pub st: Arc<Mutex<I2cState>>,
}

impl I2cBackend {
    pub fn new(mutator: Mutator, event_log: Option<File>) -> Self {
        I2cBackend {
            st: Arc::new(Mutex::new(I2cState {
                eeprom: Eeprom::new(),
                mem: None,
                mutator,
                reqs: 0,
                naks: 0,
                event_log,
                fail_rest: false,
            })),
        }
    }
}

impl VhostUserBackend for I2cBackend {
    type Bitmap = ();
    type Vring = VringRwLock;

    fn num_queues(&self) -> usize {
        1
    }
    fn max_queue_size(&self) -> usize {
        1024
    }
    fn features(&self) -> u64 {
        let base = VIRTIO_F_VERSION_1
            | VIRTIO_I2C_F_ZERO_LENGTH_REQUEST
            | VhostUserVirtioFeatures::PROTOCOL_FEATURES.bits();
        self.st.lock().unwrap().mutator.features(base)
    }
    fn acked_features(&self, f: u64) {
        info!("i2c: guest acked features {:#x}", f);
    }
    fn protocol_features(&self) -> VhostUserProtocolFeatures {
        VhostUserProtocolFeatures::MQ
    }
    fn set_event_idx(&self, enabled: bool) {
        debug!("i2c event_idx {}", enabled);
    }
    fn update_memory(&self, mem: GM) -> IoResult<()> {
        self.st.lock().unwrap().mem = Some(mem);
        Ok(())
    }
    fn reset_device(&self) {
        info!("i2c: device reset by driver");
        self.st.lock().unwrap().fail_rest = false;
    }

    fn handle_event(&self, ev: u16, evset: EventSet, vrings: &[VringRwLock], _t: usize) -> IoResult<()> {
        if evset != EventSet::IN || ev != 0 {
            return Ok(());
        }
        let vring = &vrings[0];
        let mut st = self.st.lock().unwrap();
        let gm = match &st.mem {
            Some(m) => m.clone(),
            None => return Ok(()),
        };
        let mem = gm.memory();
        let (chains, qsize): (Vec<_>, u16) = {
            let mut g = vring.get_mut();
            let q = g.get_queue_mut();
            let qs = q.size();
            (q.iter(gm.memory()).map_err(|e| io::Error::other(e.to_string()))?.collect(), qs)
        };
        let mut any = false;
        let mut mutated_any = false;
        for chain in chains {
            let head = chain.head_index();
            let mut r = Req { head, rd: vec![], wr: vec![] };
            for d in chain {
                if d.is_write_only() {
                    r.wr.push((d.addr(), d.len()));
                } else {
                    r.rd.push((d.addr(), d.len()));
                }
            }
            st.reqs += 1;
            let nreq = st.reqs;
            let rd = gather(&mem, &r.rd)?;
            let wr_total: u32 = r.wr.iter().map(|(_, l)| *l).sum();
            let (mut status, mut used_len, mut data) = st.execute(&rd, wr_total);
            let m0 = st.mutator.mutations;
            let (outcome, plan) =
                st.mutator.plan(nreq, head, qsize, &mut status, &mut used_len, &mut data, wr_total);
            if st.mutator.mutations > m0 {
                mutated_any = true;
                let detail = st.mutator.take_detail().unwrap_or_else(|| "null".into());
                st.log_event(&detail);
            }
            debug!("i2c req#{nreq} head={head} status={status} used_len={used_len} outcome={outcome:?}");
            match outcome {
                Outcome::Drop => continue,
                // wrong_completion is a blk-only pairing; on i2c complete normally
                Outcome::Hold | Outcome::Complete => {}
            }
            write_status_and_data(&mem, &r.wr, wr_total, status, &data)?;
            place_used(vring, &mem, qsize, &plan);
            any = true;
        }
        if any {
            let (should_signal, extra) = st.mutator.extra_interrupts(mutated_any);
            if should_signal {
                for _ in 0..=extra {
                    vring.signal_used_queue()?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mutate::Kind;

    fn hdr(addr7: u16, flags: u32) -> Vec<u8> {
        let mut v = ((addr7 << 1) as u16).to_le_bytes().to_vec();
        v.extend_from_slice(&[0, 0]);
        v.extend_from_slice(&flags.to_le_bytes());
        v
    }
    fn st() -> I2cState {
        I2cState { eeprom: Eeprom::new(), mem: None, mutator: Mutator::new(Kind::Benign, 0, 0.0, 0),
                   reqs: 0, naks: 0, event_log: None, fail_rest: false }
    }

    #[test]
    fn eeprom_write_then_read_back() {
        let mut s = st();
        let mut w = hdr(0x50, 0);
        w.extend_from_slice(&[0x10, 1, 2, 3, 4]);
        assert_eq!(s.execute(&w, 1).0, MSG_OK);
        let mut a = hdr(0x50, FLAGS_FAIL_NEXT);
        a.push(0x10);
        assert_eq!(s.execute(&a, 1).0, MSG_OK);
        let (st_, len, d) = s.execute(&hdr(0x50, FLAGS_M_RD), 5);
        assert_eq!((st_, len, d), (MSG_OK, 5, vec![1, 2, 3, 4]));
    }

    #[test]
    fn other_address_naks_and_fail_next_propagates() {
        let mut s = st();
        let mut a = hdr(0x28, FLAGS_FAIL_NEXT);
        a.push(0);
        assert_eq!(s.execute(&a, 1).0, MSG_ERR);
        // next request of the same transaction, even to the EEPROM, must fail
        assert_eq!(s.execute(&hdr(0x50, FLAGS_M_RD), 3).0, MSG_ERR);
        // following transaction works again
        assert_eq!(s.execute(&hdr(0x50, FLAGS_M_RD), 3).0, MSG_OK);
        assert_eq!(s.naks, 2);
    }

    #[test]
    fn wraps_at_256() {
        let mut e = Eeprom::new();
        e.write(&[0xFE, 7, 8, 9]);
        e.ptr = 0xFE;
        assert_eq!(e.read(3), vec![7, 8, 9]);
        assert_eq!(e.mem[0], 9);
    }
}
