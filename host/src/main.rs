mod blk;
mod mutate;

use std::sync::Arc;

use clap::Parser;
use log::info;
use vhost_user_backend::VhostUserDaemon;
use vm_memory::{GuestMemoryAtomic, GuestMemoryMmap};

#[derive(Parser, Debug)]
#[command(name = "saboteur", about = "Hostile vhost-user virtio device for QNX driver robustness testing")]
struct Args {
    /// vhost-user unix socket path (we listen; QEMU connects)
    #[arg(long, default_value = "/tmp/saboteur-blk.sock")]
    socket: String,
    /// RAM disk size in MiB
    #[arg(long, default_value_t = 64)]
    size_mib: u64,
    /// keep serving new vhost-user sessions after a disconnect (disk contents persist)
    #[arg(long, default_value_t = true)]
    persist: bool,
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let a = Args::parse();
    let _ = std::fs::remove_file(&a.socket);
    let backend = Arc::new(blk::BlkBackend::new(a.size_mib, mutate::Mutator::benign()));
    info!("saboteur blk: {} MiB RAM disk, listening on {}", a.size_mib, a.socket);
    loop {
        let mem = GuestMemoryAtomic::new(GuestMemoryMmap::<()>::new());
        let mut daemon = VhostUserDaemon::new("saboteur-blk".into(), backend.clone(), mem).expect("daemon");
        let r = daemon.serve(&a.socket);
        let reqs = backend.st.lock().unwrap().reqs;
        info!("session ended: {:?}; requests so far={}", r, reqs);
        if !a.persist { break; }
    }
}
