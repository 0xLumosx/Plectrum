use crate::{Recorder, Result};
use plectrum_wire::{Geometry, RunConfig};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    iterator::Signals,
};
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(clap::Args)]
pub struct RecordArgs {
    #[arg(long)]
    shm: String,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long, default_value_t = 4)]
    lanes: u32,
    #[arg(long, default_value_t = 4096)]
    slot_count: u32,
    #[arg(long, default_value_t = 256)]
    slot_bytes: u32,
}

impl RecordArgs {
    /// Poll until SIGINT or SIGTERM, then drain and finalize after producers have stopped.
    pub fn run_until_signal(self, out: &Path) -> Result<()> {
        let config = self
            .config
            .map(|path| -> Result<Box<RunConfig>> {
                Ok(serde_json::from_reader(File::open(path)?)?)
            })
            .transpose()?;
        let mut signals = Signals::new([SIGINT, SIGTERM])?;
        let geometry = Geometry {
            lane_count: self.lanes,
            slot_count: self.slot_count,
            slot_bytes: self.slot_bytes,
        };
        let mut recorder = Recorder::create(&self.shm, out, geometry, config.as_deref())?;
        println!("ready");
        while signals.pending().next().is_none() {
            if recorder.poll()? == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        println!("{}", serde_json::to_string(&recorder.finish()?)?);
        Ok(())
    }
}
