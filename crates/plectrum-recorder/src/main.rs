#![forbid(unsafe_code)]
use plectrum_recorder::{Recorder, Result};
use plectrum_wire::{Geometry, RunConfig};
use signal_hook::consts::{SIGINT, SIGTERM};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const USAGE: &str = "plectrum-recorder --shm /name --out trace.mcap [--config run.json] [--lanes 4] [--slot-count 4096] [--slot-bytes 256]\nStop producers, then send SIGINT or SIGTERM to drain and finalize.";

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut name, mut out, mut config) = (None, None, None);
    let mut g = Geometry {
        lane_count: 4,
        slot_count: 4096,
        slot_bytes: 256,
    };
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            println!("{USAGE}");
            return Ok(());
        }
        let value = args.next().ok_or(USAGE)?;
        match arg.as_str() {
            "--shm" => name = Some(value),
            "--out" => out = Some(value),
            "--config" => {
                config = Some(serde_json::from_reader::<_, Box<RunConfig>>(
                    std::fs::File::open(value)?,
                )?)
            }
            "--lanes" => g.lane_count = value.parse()?,
            "--slot-count" => g.slot_count = value.parse()?,
            "--slot-bytes" => g.slot_bytes = value.parse()?,
            _ => return Err(USAGE.into()),
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let mut recorder =
        Recorder::create(&name.ok_or(USAGE)?, out.ok_or(USAGE)?, g, config.as_deref())?;
    println!("ready");
    while !stop.load(Ordering::Relaxed) {
        if recorder.poll()? == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let health = recorder.finish()?;
    println!("{}", serde_json::to_string(&health)?);
    Ok(())
}
