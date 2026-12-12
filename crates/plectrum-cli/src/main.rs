mod mcp;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use plectrum_compare::{Comparison, FailOn, analyze, compare};
use plectrum_core::{Engine, Limits, demo::demo};
use plectrum_model::report::Report;
use serde::Deserialize;
use std::{
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "plectrum",
    version,
    about = "Record, inspect, diagnose and compare traces"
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
    Inspect(TraceArgs),
    Diagnose(TraceArgs),
    /// Compare baseline and candidate using candidate minus baseline deltas.
    Compare {
        #[command(flatten)]
        input: CompareArgs,
        #[arg(long)]
        junit: Option<PathBuf>,
    },
    /// Serve local MCP tools over stdin and stdout.
    Mcp,
    /// Record POSIX SHM to --out. Stop producers, then send SIGINT or SIGTERM to finalize.
    Record(plectrum_recorder::RecordArgs),
    Demo,
}

#[derive(clap::Args, Deserialize)]
#[serde(deny_unknown_fields)]
struct TraceArgs {
    trace: PathBuf,
    #[arg(long)]
    config: Option<PathBuf>,
}

impl TraceArgs {
    fn run(&self, inspect: bool, format: Output) -> Result<String> {
        format.report(analyze(&self.trace, self.config.as_deref(), inspect)?)
    }
}

#[derive(clap::Args, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareArgs {
    baseline: PathBuf,
    candidate: PathBuf,
    #[arg(long)]
    baseline_config: Option<PathBuf>,
    #[arg(long)]
    candidate_config: Option<PathBuf>,
    /// Fail CI on regression, coverage_drop, new_hard_violation or inconclusive.
    #[arg(long, value_parser = parse_policy)]
    fail_on: Option<FailOn>,
}

fn parse_policy(s: &str) -> serde_json::Result<FailOn> {
    serde_json::from_value(s.into())
}

impl CompareArgs {
    fn run(&self) -> Result<Comparison> {
        compare(
            &self.baseline,
            &self.candidate,
            self.baseline_config.as_deref(),
            self.candidate_config.as_deref(),
            self.fail_on,
        )
    }
}

#[derive(Clone, Copy, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Output {
    Json,
    Md,
}

impl Output {
    fn report(self, report: Report) -> Result<String> {
        Ok(match self {
            Self::Json => report.json()?,
            Self::Md => report.markdown(),
        })
    }

    fn comparison(self, report: &Comparison) -> Result<String> {
        Ok(match self {
            Self::Json => report.json()?,
            Self::Md => report.markdown(),
        })
    }
}

fn run_demo() -> Result<Report> {
    let (run, frames) = demo();
    let mut engine = Engine::new(run, Limits::default(), false)?;
    for o in frames {
        engine.push(o)?;
    }
    engine.finish(None)
}

fn write_output(path: Option<&Path>, flag: &str, content: &str) -> Result<()> {
    let mut out: Box<dyn Write> = match path {
        Some(path) => Box::new(
            File::create_new(path)
                .with_context(|| format!("create {flag} (refusing overwrite)"))?,
        ),
        None => Box::new(io::stdout().lock()),
    };
    writeln!(out, "{content}")?;
    out.flush()?;
    Ok(())
}

fn run(args: Args) -> Result<u8> {
    let mut failed = false;
    let content = match args.action {
        Action::Inspect(input) => input.run(true, args.format)?,
        Action::Diagnose(input) => input.run(false, args.format)?,
        Action::Demo => args.format.report(run_demo()?)?,
        Action::Compare { input, junit } => {
            let report = input.run()?;
            failed = report.gate_failed;
            if let Some(path) = junit {
                anyhow::ensure!(
                    Some(&path) != args.out.as_ref(),
                    "--out and --junit must differ"
                );
                write_output(Some(&path), "--junit", &report.junit())?;
            }
            args.format.comparison(&report)?
        }
        Action::Mcp => {
            anyhow::ensure!(args.out.is_none(), "mcp uses stdout, remove --out");
            mcp::serve(io::stdin().lock(), io::stdout().lock())?;
            return Ok(0);
        }
        Action::Record(record) => {
            let out = args.out.context("record: --out is required")?;
            record.run_until_signal(&out).map_err(io::Error::other)?;
            return Ok(0);
        }
    };
    write_output(args.out.as_deref(), "--out", &content)?;
    Ok(if failed { 3 } else { 0 })
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("plectrum: {e:#}");
            if e.is::<io::Error>() {
                ExitCode::FAILURE
            } else {
                ExitCode::from(2)
            }
        }
    }
}
