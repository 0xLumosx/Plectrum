mod package;
mod verify;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Build the deterministic five-file diagnostics Skill archive.
    PackAgensi {
        #[arg(long, default_value = "target/agensi/plectrum-diagnostics.zip")]
        out: PathBuf,
    },
    /// Check the archive and run the Skill in standalone and local-engine modes.
    VerifyAgensi {
        #[arg(long)]
        zip: Option<PathBuf>,
        #[arg(long)]
        plectrum_bin: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    match Args::parse().command {
        Task::PackAgensi { out } => package::pack(&root.join("integrations/agensi"), &out),
        Task::VerifyAgensi { zip, plectrum_bin } => {
            verify::verify(&root, zip.as_deref(), plectrum_bin.as_deref())
        }
    }
}
