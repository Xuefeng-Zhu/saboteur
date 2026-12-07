//! virtio-blk personality (vhost-user-blk). Benign RAM-backed disk + seeded mutation hooks.
//! The benign path is a correct device; mutators lie/stall/corrupt per docs/rules.md.
use std::fs::File;
use std::io::{self, Result as IoResult, Write as _};
use std::sync::{Arc, Mutex};

use log::{debug, info, warn};
use vhost::vhost_user::message::{VhostUserProtocolFeatures, VhostUserVirtioFeatures};
use vhost_user_backend::{VhostUserBackend, VringRwLock, VringT};
use virtio_queue::{QueueOwnedT, QueueT};
use vm_memory::{Bytes, GuestAddress, GuestAddressSpace, GuestMemoryAtomic, GuestMemoryMmap};
use vmm_sys_util::epoll::EventSet;

use crate::mutate::{Mutator, Outcome};

pub const SECTOR: u64 = 512;
const VIRTIO_F_VERSION_1: u64 = 1 << 32;
const VIRTIO_BLK_F_SEG_MAX: u64 = 1 << 2;
const VIRTIO_BLK_F_BLK_SIZE: u64 = 1 << 6;
const VIRTIO_BLK_F_FLUSH: u64 = 1 << 9;

// used ring layout (virtio 1.2 split virtqueue): flags(u16) idx(u16) then 8-byte elems {id:u32,len:u32}
const USED_RING_HEADER: u64 = 4;
const USED_ELEM_SIZE: u64 = 8;

pub const T_IN: u32 = 0;
pub const T_OUT: u32 = 1;
pub const T_FLUSH: u32 = 4;
pub const T_GET_ID: u32 = 8;
pub const S_OK: u8 = 0;
pub const S_IOERR: u8 = 1;
pub const S_UNSUPP: u8 = 2;

type GM = GuestMemoryAtomic<GuestMemoryMmap<()>>;

/// Deferred completion for wrong_completion pairing.
pub struct HeldReq {
    pub head: u16,
    pub status: u8,
    pub used_len: u32,
    pub data: Vec<u8>,
    pub wr: Vec<(GuestAddress, u32)>,
    pub wr_total: u32,
}

pub struct BlkState {
    pub disk: Vec<u8>,
    pub mem: Option<GM>,
    pub mutator: Mutator,
    pub reqs: u64,
    pub acked: u64,
    pub event_log: Option<File>,
    pub held: Option<HeldReq>,
}

impl BlkState {
    fn log_event(&mut self, detail: &str) {
        if let Some(f) = self.event_log.as_mut() {
            let line = format!(
                "{{\"req\":{},\"mutator\":\"{}\",\"seed\":{},\"detail\":{}}}\n",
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
        self.held = None;
    }
    pub fn stats_json(&self) -> String {
        format!(
            "{{\"reqs\":{},\"mutations\":{},\"mutator\":\"{}\",\"seed\":{}}}",
            self.reqs,
            self.mutator.mutations,
            self.mutator.kind.name(),
            self.mutator.seed
        )
    }
}

pub struct BlkBackend {
    pub st: Arc<Mutex<BlkState>>,
    queue_size: usize,
}

impl BlkBackend {
    pub fn new(size_mib: u64, mutator: Mutator, event_log: Option<File>) -> Self {
        BlkBackend {
            st: Arc::new(Mutex::new(BlkState {
                disk: vec![0u8; (size_mib * 1024 * 1024) as usize],
                mem: None,
                mutator,
                reqs: 0,
                acked: 0,
                event_log,
                held: None,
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
pub(crate) struct Req {
    #[allow(dead_code)]
    pub(crate) head: u16,
    pub(crate) rd: Vec<(GuestAddress, u32)>,
    pub(crate) wr: Vec<(GuestAddress, u32)>,
}

pub(crate) fn gather(mem: &GuestMemoryMmap<()>, segs: &[(GuestAddress, u32)]) -> IoResult<Vec<u8>> {
    let mut v = Vec::new();
    for (a, l) in segs {
        let mut b = vec![0u8; *l as usize];
        mem.read_slice(&mut b, *a).map_err(|e| io::Error::other(e.to_string()))?;
        v.extend_from_slice(&b);
    }
    Ok(v)
}

pub(crate) fn scatter(mem: &GuestMemoryMmap<()>, segs: &[(GuestAddress, u32)], data: &[u8]) -> IoResult<()> {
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

/// Raw writer for the used ring so mutators can lie about id/idx (bypasses add_used bounds checks).
fn write_used_elem(mem: &GuestMemoryMmap<()>, used_ring: u64, size: u16, counter: u16, id: u32, len: u32) {
    let slot = (counter % size) as u64;
    let addr = used_ring + USED_RING_HEADER + slot * USED_ELEM_SIZE;
    let _ = mem.write_slice(&id.to_le_bytes(), GuestAddress(addr));
    let _ = mem.write_slice(&len.to_le_bytes(), GuestAddress(addr + 4));
}
fn publish_used_idx(mem: &GuestMemoryMmap<()>, used_ring: u64, idx: u16) {
    let _ = mem.write_slice(&idx.to_le_bytes(), GuestAddress(used_ring + 2));
}

impl BlkState {
    /// Execute one request against the RAM disk. Returns (status, used_len incl status, data to write back).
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


pub(crate) fn write_status_and_data(
    mem: &GuestMemoryMmap<()>,
    wr: &[(GuestAddress, u32)],
    wr_total: u32,
    status: u8,
    data: &[u8],
) -> IoResult<()> {
    if !data.is_empty() {
        scatter(mem, wr, data)?;
    }
    if wr_total > 0 {
        let mut rem = wr_total - 1;
        for (a, l) in wr {
            if rem < *l {
                mem.write_slice(&[status], GuestAddress(a.0 + rem as u64)).ok();
                break;
            }
            rem -= *l;
        }
    }
    Ok(())
}

pub(crate) fn place_used(vring: &VringRwLock, mem: &GuestMemoryMmap<()>, qsize: u16, plan: &crate::mutate::UsedPlan) {
    let needs_raw = plan.raw || plan.idx_delta != 0 || plan.dup_id.is_some();
    if needs_raw {
        let mut g = vring.get_mut();
        let q = g.get_queue_mut();
        let used_ring = q.used_ring();
        let base = q.next_used();
        write_used_elem(mem, used_ring, qsize, base, plan.id as u32, plan.len);
        let mut counter = base.wrapping_add(1);
        q.set_next_used(counter);
        if let Some(dup) = plan.dup_id {
            write_used_elem(mem, used_ring, qsize, counter, dup as u32, plan.len);
            counter = counter.wrapping_add(1);
            q.set_next_used(counter);
        }
        let published = (counter as i32 + plan.idx_delta) as u16;
        publish_used_idx(mem, used_ring, published);
    } else if let Err(e) = vring.add_used(plan.id, plan.len) {
        warn!("add_used: {e}");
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
        let qsize = self.queue_size as u16;
        let mut mutated_any = false;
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
            let nreq = st.reqs;
            let (mut status, mut used_len, mut data) = st.execute(&mem, &r)?;
            debug!("req#{nreq} head={head} status={status} used_len={used_len} data={} wr={}", data.len(), r.wr.iter().map(|(_,l)|*l).sum::<u32>());
            let wr_total: u32 = r.wr.iter().map(|(_, l)| *l).sum();

            let m0 = st.mutator.mutations;
            let (outcome, plan) =
                st.mutator.plan(nreq, head, qsize, &mut status, &mut used_len, &mut data, wr_total);
            let fired = st.mutator.mutations > m0;
            if fired {
                mutated_any = true;
                let detail = st.mutator.take_detail().unwrap_or_else(|| "null".into());
                st.log_event(&detail);
            }

            if matches!(outcome, Outcome::Drop) {
                continue; // never complete (hang / needs_reset)
            }
            if matches!(outcome, Outcome::Hold) {
                st.held = Some(HeldReq {
                    head,
                    status,
                    used_len,
                    data,
                    wr: r.wr.clone(),
                    wr_total,
                });
                continue;
            }

            // If a prior request was held (wrong_completion), swap payloads and
            // complete the current request first, then the held one (out of order).
            if let Some(mut held) = st.held.take() {
                std::mem::swap(&mut data, &mut held.data);
                std::mem::swap(&mut status, &mut held.status);
                std::mem::swap(&mut used_len, &mut held.used_len);
                // plan.len should follow used_len for the current completion
                let mut plan_cur = plan;
                plan_cur.id = head;
                plan_cur.len = used_len;
                let plan_held = crate::mutate::UsedPlan {
                    id: held.head,
                    len: held.used_len,
                    idx_delta: 0,
                    dup_id: None,
                    raw: false,
                };
                st.mutator.mutations += 1;
                st.log_event(&format!(
                    "{{\"swap\":true,\"first_complete_head\":{},\"held_head\":{}}}",
                    head, held.head
                ));
                mutated_any = true;
                write_status_and_data(&mem, &r.wr, wr_total, status, &data)?;
                place_used(vring, &mem, qsize, &plan_cur);
                write_status_and_data(&mem, &held.wr, held.wr_total, held.status, &held.data)?;
                place_used(vring, &mem, qsize, &plan_held);
                any = true;
                continue;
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
