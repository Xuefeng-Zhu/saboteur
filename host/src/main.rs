mod blk;
mod mutate;
mod rng;

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use clap::{Parser, Subcommand};
use log::{info, warn};
use vhost_user_backend::VhostUserDaemon;
use vm_memory::{GuestMemoryAtomic, GuestMemoryMmap};

use mutate::{Kind, Mutator};

#[derive(Parser, Debug)]
#[command(name = "saboteur", about = "Hostile vhost-user virtio device for QNX driver robustness testing")]
struct Args {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    /// vhost-user unix socket path (we listen; QEMU connects)
    #[arg(long, default_value = "/tmp/saboteur-blk.sock")]
    socket: String,
    /// RAM disk size in MiB
    #[arg(long, default_value_t = 64)]
    size_mib: u64,
    /// keep serving new vhost-user sessions after a disconnect (disk contents persist)
    #[arg(long, default_value_t = true)]
    persist: bool,
    /// mutator name (see --list-mutators); default benign
    #[arg(long, default_value = "benign")]
    mutator: String,
    /// PRNG seed for replayable mutations
    #[arg(long, default_value_t = 1u64)]
    seed: u64,
    /// per-request mutation probability after --after
    #[arg(long, default_value_t = 0.05)]
    rate: f64,
    /// serve this many requests correctly before mutations begin
    #[arg(long, default_value_t = 0u64)]
    after: u64,
    /// append one JSON line per applied mutation
    #[arg(long)]
    event_log: Option<PathBuf>,
    /// unix stream control socket: SET <mutator> <seed> <rate> <after> | STATS | LIST
    #[arg(long)]
    control: Option<PathBuf>,
    /// print mutator table and exit
    #[arg(long, default_value_t = false)]
    list_mutators: bool,
    /// alias: set mutator + seed as if `saboteur --mutator X --seed N` (for demo scripts)
    #[arg(long)]
    replay_seed: Option<u64>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Replay a prior finding: same as --mutator/--seed/--rate/--after (defaults rate=1 after=0).
    Replay {
        #[arg(long)]
        seed: u64,
        #[arg(long, default_value = "silent_corrupt")]
        mutator: String,
        #[arg(long, default_value_t = 1.0)]
        rate: f64,
        #[arg(long, default_value_t = 0u64)]
        after: u64,
    },
}

fn make_mutator(name: &str, seed: u64, rate: f64, after: u64) -> Result<Mutator, String> {
    let kind = Kind::from_name(name).ok_or_else(|| format!("unknown mutator `{name}`"))?;
    Ok(Mutator::new(kind, seed, rate, after))
}

fn serve_control(path: PathBuf, backend: Arc<blk::BlkBackend>) {
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            warn!("control socket bind {path:?}: {e}");
            return;
        }
    };
    info!("control socket listening on {}", path.display());
    for conn in listener.incoming() {
        match conn {
            Ok(s) => {
                let be = backend.clone();
                thread::spawn(move || handle_control_client(s, be));
            }
            Err(e) => warn!("control accept: {e}"),
        }
    }
}

fn handle_control_client(stream: UnixStream, backend: Arc<blk::BlkBackend>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut writer = stream;
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let parts: Vec<&str> = line.trim().split_whitespace().collect();
        let resp = match parts.as_slice() {
            ["STATS"] => {
                let st = backend.st.lock().unwrap();
                st.stats_json() + "\n"
            }
            ["LIST"] => mutate::list_table(),
            ["SET", name, seed, rate, after] => {
                match (
                    make_mutator(
                        name,
                        seed.parse().unwrap_or(0),
                        rate.parse().unwrap_or(0.05),
                        after.parse().unwrap_or(0),
                    ),
                    (),
                ) {
                    (Ok(m), ()) => {
                        let mut st = backend.st.lock().unwrap();
                        info!(
                            "control SET mutator={} seed={} rate={} after={}",
                            m.kind.name(),
                            m.seed,
                            m.rate,
                            m.after
                        );
                        st.set_mutator(m);
                        "OK\n".into()
                    }
                    (Err(e), ()) => format!("ERR {e}\n"),
                }
            }
            _ => "ERR usage: SET <mutator> <seed> <rate> <after> | STATS | LIST\n".into(),
        };
        if writer.write_all(resp.as_bytes()).is_err() {
            break;
        }
        let _ = writer.flush();
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut a = Args::parse();
    if a.list_mutators {
        print!("{}", mutate::list_table());
        return;
    }
    if let Some(Cmd::Replay { seed, mutator, rate, after }) = a.cmd.take() {
        a.seed = seed;
        a.mutator = mutator;
        a.rate = rate;
        a.after = after;
    }
    if let Some(s) = a.replay_seed {
        a.seed = s;
    }
    let mutator = make_mutator(&a.mutator, a.seed, a.rate, a.after).unwrap_or_else(|e| {
        eprintln!("{e}\n{}", mutate::list_table());
        std::process::exit(2);
    });
    let event_log = a.event_log.as_ref().map(|p| {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap_or_else(|e| panic!("event-log {p:?}: {e}"))
    });
    let _ = std::fs::remove_file(&a.socket);
    let backend = Arc::new(blk::BlkBackend::new(a.size_mib, mutator, event_log));
    if let Some(c) = a.control.clone() {
        let be = backend.clone();
        thread::spawn(move || serve_control(c, be));
    }
    info!(
        "saboteur blk: {} MiB RAM disk, mutator={} seed={} rate={} after={}, listening on {}",
        a.size_mib,
        a.mutator,
        a.seed,
        a.rate,
        a.after,
        a.socket
    );
    loop {
        let mem = GuestMemoryAtomic::new(GuestMemoryMmap::<()>::new());
        let mut daemon =
            VhostUserDaemon::new("saboteur-blk".into(), backend.clone(), mem).expect("daemon");
        let r = daemon.serve(&a.socket);
        let reqs = backend.st.lock().unwrap().reqs;
        info!("session ended: {:?}; requests so far={}", r, reqs);
        if !a.persist {
            break;
        }
    }
}
