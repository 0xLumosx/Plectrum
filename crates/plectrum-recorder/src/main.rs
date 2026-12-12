#![forbid(unsafe_code)]
use clap::Parser;
use plectrum_recorder::{RecordArgs, Result};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    about = "Record POSIX SHM to MCAP. Stop producers, then send SIGINT or SIGTERM to finalize."
)]
struct Args {
    #[command(flatten)]
    record: RecordArgs,
    #[arg(long)]
    out: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    args.record.run_until_signal(&args.out)
}
