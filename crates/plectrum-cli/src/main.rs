use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use plectrum_core::{Engine, Limits, analyze_mcap, demo::demo};
use plectrum_model::{
    hash_reader,
    legacy::{self, Format},
    report::Report,
};
use std::{
    fs::{self, File},
    io::{self, BufReader, Seek, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "plectrum",
    version,
    about = "Record and inspect traces and diagnose tracking deviations"
)]
struct Args {
    #[command(subcommand)]
    action: Action,
    #[arg(long, global = true, value_enum, default_value = "json")]
    format: Output,
    #[arg(long, global = true)]
    out: Option<PathBuf>,
}
#[derive(Subcommand)]
enum Action {
    Inspect {
        trace: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
    },
    Diagnose {
        trace: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
    },
    /// Record POSIX SHM to --out. Stop producers, then send SIGINT or SIGTERM to finalize.
    Record(plectrum_recorder::RecordArgs),
    Demo,
}
#[derive(Clone, Copy, ValueEnum)]
enum Output {
    Json,
    Md,
}

fn load(trace: &Path, config: Option<&Path>, inspect: bool) -> Result<Report> {
    let ext = trace.extension().and_then(|x| x.to_str()).unwrap_or("");
    let format = match ext {
        "csv" => Some(Format::Csv),
        "jsonl" => Some(Format::Jsonl),
        "mcap" => None,
        _ => bail!("trace: expected .csv, .jsonl or .mcap"),
    };
    let mut input = BufReader::new(File::open(trace).context("open trace")?);
    let sibling = trace.with_file_name("run.json");
    let path = config.or_else(|| format.map(|_| sibling.as_path()));
    let bytes = path.map(fs::read).transpose().context("open run.json")?;
    let run = bytes.as_deref().map(legacy::parse_run).transpose()?;
    let mut report = if let Some(fmt) = format {
        let (run, observations) = legacy::read_table(run.unwrap(), &mut input, fmt)?;
        let mut engine = Engine::new(run, Limits::default(), inspect)?;
        for o in observations {
            engine.push(o)?;
        }
        engine.finish(None)?
    } else {
        analyze_mcap(&mut input, run, inspect)?
    };
    input.rewind()?;
    report
        .input_sha256
        .insert("trace".into(), hash_reader(input)?);
    if let Some(config) = bytes {
        report
            .input_sha256
            .insert("config".into(), hash_reader(&config[..])?);
    }
    Ok(report)
}

fn run_demo() -> Result<Report> {
    let (run, frames) = demo();
    let mut engine = Engine::new(run, Limits::default(), false)?;
    for o in frames {
        engine.push(o)?;
    }
    engine.finish(None)
}

fn render(report: Report, format: Output, path: Option<PathBuf>) -> Result<()> {
    let content = match format {
        Output::Json => report.json()?,
        Output::Md => report.markdown(),
    };
    let mut out: Box<dyn Write> = match path {
        Some(path) => {
            Box::new(File::create_new(path).context("create --out (refusing overwrite)")?)
        }
        None => Box::new(io::stdout().lock()),
    };
    writeln!(out, "{content}")?;
    out.flush()?;
    Ok(())
}
fn main() -> ExitCode {
    let args = Args::parse();
    let result = match args.action {
        Action::Inspect { trace, config } => load(&trace, config.as_deref(), true),
        Action::Diagnose { trace, config } => load(&trace, config.as_deref(), false),
        Action::Demo => run_demo(),
        Action::Record(record) => {
            let Some(out) = args.out else {
                eprintln!("plectrum record: --out is required");
                return ExitCode::from(2);
            };
            return match record.run_until_signal(&out) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("plectrum record: {e}");
                    ExitCode::FAILURE
                }
            };
        }
    };
    let report = match result {
        Ok(r) => r,
        Err(e) => {
            eprintln!("plectrum: {e:#}");
            return if e.is::<io::Error>() {
                ExitCode::FAILURE
            } else {
                ExitCode::from(2)
            };
        }
    };
    match render(report, args.format, args.out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("plectrum: {e:#}");
            ExitCode::FAILURE
        }
    }
}
