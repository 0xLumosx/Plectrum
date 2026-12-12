#![cfg(target_os = "linux")]

use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

struct Case {
    dir: PathBuf,
    shm: String,
    recorder: Option<Child>,
}

impl Drop for Case {
    fn drop(&mut self) {
        if let Some(child) = &mut self.recorder {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(format!("/dev/shm{}", self.shm));
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn success(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn cpp17_probe_to_record_inspect_and_diagnose() {
    let id = format!(
        "{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(format!("removable-plectrum-e2e-{id}"));
    fs::create_dir(&dir).unwrap();
    let mut case = Case {
        dir,
        shm: format!("/plectrum_{id}"),
        recorder: None,
    };
    let producer = case.dir.join("pinch");
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    success(
        Command::new(std::env::var_os("CXX").unwrap_or_else(|| "c++".into()))
            .args([
                "-std=c++17",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-pedantic",
                "-I",
            ])
            .arg(crate_dir.join("../../include"))
            .arg(crate_dir.join("tests/fixtures/pinch.cpp"))
            .args(["-lrt", "-o"])
            .arg(&producer),
    );
    let config = case.dir.join("run.json");
    fs::write(
        &config,
        include_bytes!("../../plectrum-core/tests/data/run.json"),
    )
    .unwrap();
    let trace = case.dir.join("trace.mcap");
    let cli = env!("CARGO_BIN_EXE_plectrum");
    case.recorder = Some(
        Command::new(cli)
            .args([
                "record",
                "--shm",
                &case.shm,
                "--lanes",
                "1",
                "--slot-count",
                "256",
            ])
            .arg("--out")
            .arg(&trace)
            .arg("--config")
            .arg(&config)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let recorder = case.recorder.as_mut().unwrap();
    let mut ready = String::new();
    BufReader::new(recorder.stdout.as_mut().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(ready.trim(), "ready");
    success(Command::new(&producer).arg(&case.shm));
    success(Command::new("kill").args(["-TERM", &recorder.id().to_string()]));
    assert_eq!(recorder.wait().unwrap().code(), Some(0));
    assert!(!Path::new(&format!("/dev/shm{}", case.shm)).exists());

    let json =
        |args: &mut Command| -> Value { serde_json::from_slice(&success(args).stdout).unwrap() };
    let inspect = json(Command::new(cli).arg("inspect").arg(&trace));
    let diagnosis = json(
        Command::new(cli)
            .arg("diagnose")
            .arg(&trace)
            .arg("--config")
            .arg(&config),
    );
    for report in [&inspect, &diagnosis] {
        assert_eq!(report["capture_complete"], true);
        assert_eq!(report["container_truncated"], false);
        assert_eq!(report["clocks"][0]["clock_domain"], "host_monotonic");
        assert_eq!(report["coverage"]["streams"]["target"]["samples"], 7);
        assert_eq!(report["coverage"]["streams"]["command"]["samples"], 121);
        assert_eq!(
            report["coverage"]["streams"]["command"]["interval_median_ns"],
            1_000_000.0
        );
        let command = &report["cycles"][0]["command"];
        assert_eq!(command["hold"], "fail");
        assert_eq!(command["hold_max_mm"], 6.0);
        assert_eq!(command["unexpected_openings"], 1);
    }

    assert_eq!(diagnosis["summary"]["fail"], 1);
    let findings = diagnosis["findings"].as_array().unwrap();
    let closure = findings
        .iter()
        .find(|f| f["code"] == "closure_gap_exceeded")
        .unwrap();
    assert_eq!(closure["sample_id"], 2);
    assert_eq!(closure["evidence"]["association_basis"], "explicit");
    let frontier = closure["frontier"].as_array().unwrap();
    assert_eq!(frontier.len(), 1);
    assert_eq!(frontier[0]["last_passing_stage"], "proposal");
    assert_eq!(frontier[0]["first_failing_stage"], "limited");
    assert_eq!(frontier[0]["target_error"], 8.1);
    assert_eq!(frontier[0]["excess"], 6.6);
    let increment = closure["increments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["from"] == "proposal" && i["to"] == "limited")
        .unwrap();
    assert!((increment["delta_a"].as_f64().unwrap() - 7.9).abs() < 1e-12);
    assert_eq!(closure["persists_to_command"], true);

    let opening = findings
        .iter()
        .find(|f| f["code"] == "unexpected_opening")
        .unwrap();
    assert_eq!(opening["stage"], "command");
    assert_eq!(opening["phase"], "hold");
    assert_eq!(opening["t_source_ns"], 73_000_000);
    assert_eq!(opening["observed"], 6.0);
    assert_eq!(opening["evidence"]["association_basis"], "explicit");
}
