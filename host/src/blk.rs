//! virtio-blk personality (vhost-user-blk). Benign RAM-backed disk + mutation hooks.
use std::io::{self, Result as IoResult};
use std::sync::{Arc, Mutex};

use log::{debug, info, warn};
use vhost::vhost_user::message::{VhostUserProtocolFeatures, VhostUserVirtioFeatures};
use vhost_user_backend::{VhostUserBackend, VringRwLock, VringT};
use virtio_queue::QueueOwnedT;
use vm_memory::{Bytes, GuestAddress, GuestAddressSpace, GuestMemoryAtomic, GuestMemoryMmap};
use vmm_sys_util::epoll::EventSet;

use crate::mutate::{Mutator, Outcome};

pub const SECTOR: u64 = 512;
const VIRTIO_F_VERSION_1: u64 = 1 << 32;
const VIRTIO_BLK_F_SEG_MAX: u64 = 1 << 2;
const VIRTIO_BLK_F_BLK_SIZE: u64 = 1 << 6;
const VIRTIO_BLK_F_FLUSH: u64 = 1 << 9;

pub const T_IN: u32 = 0;
pub const T_OUT: u32 = 1;
pub const T_FLUSH: u32 = 4;
pub const T_GET_ID: u32 = 8;
pub const S_OK: u8 = 0;
pub const S_IOERR: u8 = 1;
pub const S_UNSUPP: u8 = 2;

type GM = GuestMemoryAtomic<GuestMemoryMmap<()>>;

pub struct BlkState {
    pub disk: Vec<u8>,
    pub mem: Option<GM>,
    pub mutator: Mutator,
    pub reqs: u64,
    pub acked: u64,
}

pub struct BlkBackend {
    pub st: Arc<Mutex<BlkState>>,
    queue_size: usize,
}

impl BlkBackend {
    pub fn new(size_mib: u64, mutator: Mutator) -> Self {
        BlkBackend {
            st: Arc::new(Mutex::new(BlkState {
                disk: vec![0u8; (size_mib * 1024 * 1024) as usize],
                mem: None,
                mutator,
                reqs: 0,
                acked: 0,
            })),
            queue_size: 256,
        }
    }

    pub fn config_bytes(st: &mut BlkState) -> Vec<u8> {
        let mut c = vec![0u8; 60];
        let real_cap = st.disk.len() as u64 / SECTOR;
        let cap = st.mutator.config_capacity(real_cap);
        c[0..8].copy_from_slice(&cap.to_le_bytes());
        c[8..12].copy_from_slice(&(1u32 << 20).to_le_bytes()); // size_max (unused w/o F_SIZE_MAX)
        c[12..16].copy_from_slice(&126u32.to_le_bytes()); // seg_max
        c[20..24].copy_from_slice(&512u32.to_le_bytes()); // blk_size
        c
    }
}

/// One request's descriptors flattened.
struct Req {
    head: u16,
    rd: Vec<(GuestAddress, u32)>,
    wr: Vec<(GuestAddress, u32)>,
}

fn gather(mem: &GuestMemoryMmap<()>, segs: &[(GuestAddress, u32)]) -> IoResult<Vec<u8>> {
    let mut v = Vec::new();
    for (a, l) in segs {
        let mut b = vec![0u8; *l as usize];
        mem.read_slice(&mut b, *a).map_err(|e| io::Error::other(e.to_string()))?;
        v.extend_from_slice(&b);
    }
    Ok(v)
}

fn scatter(mem: &GuestMemoryMmap<()>, segs: &[(GuestAddress, u32)], data: &[u8]) -> IoResult<()> {
    let mut off = 0usize;
    for (a, l) in segs {
        if off >= data.len() {
            break;
        }
        let n = (*l as usize).min(data.len() - off);
        mem.write_slice(&data[off..off + n], *a).map_err(|e| io::Error::other(e.to_string()))?;
        off += n;
    }
    Ok(())
}

impl BlkState {
    /// Execute one request against the RAM disk. Returns (status, bytes written to guest incl. status).
    fn execute(&mut self, mem: &GuestMemoryMmap<()>, r: &Req) -> IoResult<(u8, u32, Vec<u8>)> {
        let rd = gather(mem, &r.rd)?;
        if rd.len() < 16 {
            return Ok((S_IOERR, 0, vec![]));
        }
        let typ = u32::from_le_bytes(rd[0..4].try_into().unwrap());
        let sector = u64::from_le_bytes(rd[8..16].try_into().unwrap());
        let wr_total: u64 = r.wr.iter().map(|(_, l)| *l as u64).sum();
        if wr_total == 0 {
            return Ok((S_IOERR, 0, vec![]));
        }
        let data_room = (wr_total - 1) as usize; // last writable byte is status
        let disk_len = self.disk.len() as u64;
        match typ {
            T_IN => {
                let off = sector * SECTOR;
                if off + data_room as u64 > disk_len {
                    return Ok((S_IOERR, 1, vec![]));
                }
                let d = self.disk[off as usize..off as usize + data_room].to_vec();
                Ok((S_OK, data_room as u32 + 1, d))
            }
            T_OUT => {
                let data = &rd[16..];
                let off = sector * SECTOR;
                if off + data.len() as u64 > disk_len {
                    return Ok((S_IOERR, 1, vec![]));
                }
                self.disk[off as usize..off as usize + data.len()].copy_from_slice(data);
                Ok((S_OK, 1, vec![]))
            }
            T_FLUSH => Ok((S_OK, 1, vec![])),
            T_GET_ID => {
                let mut id = b"saboteur-blk".to_vec();
                id.resize(data_room.min(20), 0);
                let n = id.len() as u32;
                Ok((S_OK, n + 1, id))
            }
            _ => Ok((S_UNSUPP, 1, vec![])),
        }
    }
}

impl VhostUserBackend for BlkBackend {
    type Bitmap = ();
    type Vring = VringRwLock;

    fn num_queues(&self) -> usize {
        1
    }
    fn max_queue_size(&self) -> usize {
        self.queue_size
    }
    fn features(&self) -> u64 {
        let base = VIRTIO_F_VERSION_1
            | VIRTIO_BLK_F_SEG_MAX
            | VIRTIO_BLK_F_BLK_SIZE
            | VIRTIO_BLK_F_FLUSH
            | VhostUserVirtioFeatures::PROTOCOL_FEATURES.bits();
        self.st.lock().unwrap().mutator.features(base)
    }
    fn acked_features(&self, f: u64) {
        let mut st = self.st.lock().unwrap();
        st.acked = f;
        info!("guest acked features {:#x}", f);
    }
    fn protocol_features(&self) -> VhostUserProtocolFeatures {
        VhostUserProtocolFeatures::CONFIG | VhostUserProtocolFeatures::MQ
    }
    fn set_event_idx(&self, enabled: bool) {
        debug!("event_idx {}", enabled);
    }
    fn get_config(&self, offset: u32, size: u32) -> Vec<u8> {
        let mut st = self.st.lock().unwrap();
        let c = Self::config_bytes(&mut st);
        let s = offset as usize;
        let e = (s + size as usize).min(c.len());
        if s >= e {
            return vec![0; size as usize];
        }
        let mut v = c[s..e].to_vec();
        v.resize(size as usize, 0);
        v
    }
    fn update_memory(&self, mem: GM) -> IoResult<()> {
        self.st.lock().unwrap().mem = Some(mem);
        Ok(())
    }
    fn reset_device(&self) {
        info!("device reset by driver");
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
        let chains: Vec<_> = {
            let mut g = vring.get_mut();
            let q = g.get_queue_mut();
            q.iter(gm.memory()).map_err(|e| io::Error::other(e.to_string()))?.collect()
        };
        let mut any = false;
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
            let (mut status, mut used_len, mut data) = st.execute(&mem, &r)?;
            let wr_total: u32 = r.wr.iter().map(|(_, l)| *l).sum();
            let nreq = st.reqs;
            let out = st.mutator.on_complete(nreq, &mut status, &mut used_len, &mut data, wr_total);
            if matches!(out, Outcome::Drop) {
                continue; // never complete (hang)
            }
            if !data.is_empty() {
                scatter(&mem, &r.wr, &data)?;
            }
            if wr_total > 0 {
                // status byte = last writable byte
                let mut rem = wr_total - 1;
                for (a, l) in &r.wr {
                    if rem < *l {
                        mem.write_slice(&[status], GuestAddress(a.0 + rem as u64)).ok();
                        break;
                    }
                    rem -= *l;
                }
            }
            let id = st.mutator.used_id(head, self.queue_size as u16);
            if let Err(e) = vring.add_used(id, used_len) {
                warn!("add_used: {e}");
            }
            any = true;
        }
        if any {
            let storms = st.mutator.extra_interrupts();
            for _ in 0..=storms {
                vring.signal_used_queue()?;
            }
        }
        Ok(())
    }
}
