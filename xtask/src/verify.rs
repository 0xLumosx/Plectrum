use crate::package::{self, SCRIPT};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, path::Path, process::Command};

pub fn verify(root: &Path, zip: Option<&Path>, binary: Option<&Path>) -> Result<()> {
    let workspace = tempfile::Builder::new()
        .prefix("plectrum-agensi-")
        .tempdir()?;
    let directory = workspace.path();
    let generated = directory.join("plectrum-diagnostics.zip");
    let archive = match zip {
        Some(archive) => archive,
        None => {
            package::pack(&root.join("integrations/agensi"), &generated)?;
            &generated
        }
    };
    let skill = directory.join("skill");
    package::unpack(archive, &skill)?;
    let standalone_python = Python {
        skill: &skill,
        local_path: None,
    };
    standalone(directory, &standalone_python)?;
    println!(
        "Agensi standalone: demo, triage routes, label dispositions and comparison gates passed"
    );
    let on_path = env::var_os("PATH").and_then(|paths| {
        env::split_paths(&paths)
            .map(|p| p.join("plectrum"))
            .find(|p| p.is_file())
    });
    let adjacent = env::current_exe()?.with_file_name("plectrum");
    let Some(binary) = binary
        .map(Path::to_owned)
        .or(on_path)
        .or_else(|| adjacent.is_file().then_some(adjacent))
    else {
        println!("Agensi local engine: skipped (plectrum unavailable)");
        return Ok(());
    };
    let binary = binary
        .canonicalize()
        .context("locate plectrum executable")?;
    let bin_dir = directory.join("bin");
    fs::create_dir(&bin_dir)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(binary, bin_dir.join("plectrum"))?;
    #[cfg(not(unix))]
    fs::copy(binary, bin_dir.join("plectrum"))?;
    let engine_python = Python {
        skill: &skill,
        local_path: Some(&bin_dir),
    };
    local_engine(root, &engine_python, directory)?;
    println!("Agensi local engine: two MCAP diagnoses and strict replay regression gate passed");
    Ok(())
}

struct Python<'a> {
    skill: &'a Path,
    local_path: Option<&'a Path>,
}

impl Python<'_> {
    fn run(&self, args: &[&str], code: i32) -> Result<Value> {
        let mut command = Command::new("python3");
        command.args(["-I", "-S", SCRIPT]).current_dir(self.skill);
        if let Some(bin_dir) = self.local_path {
            let paths = env::var_os("PATH").unwrap_or_default();
            let path = env::join_paths(
                std::iter::once(bin_dir.to_owned()).chain(env::split_paths(&paths)),
            )?;
            command
                .env("PATH", path)
                .env_remove("PLECTRUM_DISABLE_LOCAL_BIN");
        } else {
            command.env("PLECTRUM_DISABLE_LOCAL_BIN", "1");
        }
        let result = command
            .args(args)
            .output()
            .context("run isolated Python 3.11+")?;
        ensure!(
            result.status.code() == Some(code),
            "{args:?}: expected exit {code}, got {}; stdout: {}; stderr: {}",
            result.status,
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout)
            .with_context(|| format!("{args:?}: invalid JSON output"))
    }
}

fn write_json(directory: &Path, name: &str, data: &Value) -> Result<String> {
    let path = directory.join(name);
    fs::write(&path, serde_json::to_vec(data)?)?;
    path.into_os_string()
        .into_string()
        .ok()
        .context("non-UTF-8 fixture path")
}

fn standalone(directory: &Path, python: &Python<'_>) -> Result<()> {
    let demo = python.run(&["demo"], 0)?;
    ensure!(
        demo["mode"] == "standalone"
            && demo["report"]["schema"] == "plectrum.report.v1"
            && demo["audit"]["triage_route"] == "upstream_request_or_timing"
            && demo["comparison"]["inconclusive"] == true,
        "incomplete demo: {demo}"
    );
    let stage_coverage = json!({
        "samples": 4, "matched": 4, "contract_violations": 0, "by_design_samples": 0,
    });
    let mut report = json!({
        "schema":"plectrum.report.v1", "run_id":"audit", "trial_id":"one",
        "capture_complete":true, "container_truncated":false,
        "capture_health":{"finalized": true, "unattributed_drops":0, "rejected_frames":0,
            "streams":[{"name":"command","produced_count":4,"consumed_count":4,
                        "persisted_count":4,"probe_dropped_count":0,"seq_gaps":[]}]},
        "coverage":{"streams":{"command":stage_coverage,"limiter":stage_coverage,"motor":stage_coverage}},
        "summary":{"pass":4,"fail":0,"inconclusive":0,"evaluable":4},
        "cycles": (0..4).map(|i| json!({"cycle_id":i.to_string(),"status":"pass",
            "command":{"status":"pass","tracking":"pass"}, "feedback":{"motor":{"status":"fail"}},
            "grasp_success":null})).collect::<Vec<_>>(),
        "findings":[],
    });
    for (route, disposition) in [
        ("hardware_vendor_tool", "accept"),
        ("upstream_request_or_timing", "relabel_or_trim"),
        ("stage_contract_or_tracking_fault", "exclude"),
        ("evidence_insufficient", "exclude"),
    ] {
        match route {
            "upstream_request_or_timing" => {
                let limiter = &mut report["coverage"]["streams"]["limiter"];
                limiter["explained_by_contract"] = json!(true);
                limiter.as_object_mut().unwrap().remove("by_design_samples");
                let path = write_json(directory, "report.json", &report)?;
                let result = python.run(&["audit-report", &path], 0)?;
                ensure!(
                    result["triage_route"] == "evidence_insufficient"
                        && result["label_disposition"] == "quarantine"
                        && result["contract_explained_stages"] == json!([]),
                    "unsupported contract explanation accepted: {result}"
                );
                report["coverage"]["streams"]["limiter"]["by_design_samples"] = json!(2);
                report["cycles"][0]["cross_chain"] = json!([{"name":"hand_before_lift",
                    "status":"fail","uncertainty_ns":0,"measured_margin_ms":-50}]);
            }
            "stage_contract_or_tracking_fault" => {
                report["coverage"]["streams"]["limiter"]["contract_violations"] = json!(1);
            }
            "evidence_insufficient" => {
                report["capture_health"]["streams"][0]["consumed_count"] = json!(3);
                report["capture_health"]["unattributed_drops"] = json!(1);
                report["cycles"][0]["grasp_success"] = json!(true);
                report["cycles"][0]["cross_chain"][0]["uncertainty_ns"] = Value::Null;
                report["findings"] = json!([{"stage":"limiter","same_source_causality":true,
                    "evidence":{"value_origin":"derived","association_basis":"inferred"}}]);
            }
            _ => {}
        }
        let path = write_json(directory, "report.json", &report)?;
        let result = python.run(&["audit-report", &path], 0)?;
        ensure!(
            result["triage_route"] == route && result["label_disposition"] == disposition,
            "expected {route} and {disposition}: {result}"
        );
        if route == "evidence_insufficient" {
            ensure!(
                result["grasp_outcomes"][0]["grasp_success"].is_null()
                    && result["capture_gaps"]
                        .as_array()
                        .is_some_and(|gaps| gaps.len() >= 3)
                    && result["evidence_issues"]
                        .as_array()
                        .is_some_and(|issues| issues.len() == 3),
                "integrity and evidence issues escaped audit: {result}"
            );
        }
    }

    let a = write_json(directory, "baseline.json", &json!([report, report, report]))?;
    report["trial_id"] = json!("another-trial");
    report["coverage"]["streams"]["command"]["matched"] = json!(1);
    let b = write_json(directory, "candidate.json", &json!([report, report]))?;
    let compare = python.run(
        &[
            "audit-compare",
            &a,
            &b,
            "--min-trials",
            "3",
            "--fail-on",
            "regression",
        ],
        3,
    )?;
    ensure!(
        compare["independent_trials"] == json!({"baseline":1,"candidate":1})
            && compare["inconclusive"] == true
            && compare["gate_failed"] == true
            && compare["coverage_degraded"] == true
            && compare["regression"].is_null(),
        "pseudoreplication and coverage audit failed: {compare}"
    );
    python.run(&["compare", &a, &b, "--fail-on", "coverage_drop"], 3)?;

    let trial = |id: &str| {
        let mut run = report.clone();
        run["trial_id"] = json!(id);
        run
    };
    let mut experimental = json!({
        "schema": "plectrum.compare.v1", "tier": "experimental_trial_comparison",
        "baseline": trial("a1"), "additional_baseline": [trial("a2"), trial("a3")],
        "candidate": trial("b1"), "additional_candidate": [trial("b2"), trial("b3")],
        "attribution_allowed": true, "inconclusive": false, "regression": true,
        "new_hard_violations": [{"stage": "limiter", "code": "contract_overspeed"}],
    });
    let path = write_json(directory, "experimental-comparison.json", &experimental)?;
    let result = python.run(
        &["audit-compare", &path, "--fail-on", "new_hard_violation"],
        3,
    )?;
    ensure!(
        result["tier"] == "experimental_trial_comparison"
            && result["independent_trials"] == json!({"baseline": 3, "candidate": 3})
            && result["attribution_allowed"] == true
            && result["inconclusive"] == false
            && result["regression"] == true
            && result["new_hard_violations"] == experimental["new_hard_violations"],
        "experimental comparison lost evidence: {result}"
    );
    for field in ["regression", "inconclusive"] {
        let mut invalid = experimental.clone();
        invalid.as_object_mut().unwrap().remove(field);
        let expected = format!("expected boolean {field}");
        for value in [None, Some(json!(0))] {
            if let Some(value) = value {
                invalid[field] = value;
            }
            let path = write_json(directory, "invalid-comparison.json", &invalid)?;
            let error = python.run(&["audit-compare", &path], 2)?;
            ensure!(
                error["error"] == expected,
                "unexpected verdict error: {error}"
            );
        }
    }
    experimental["new_hard_violations"] = json!([]);
    experimental["regression"] = json!(false);
    experimental["coverage_issues"] = json!(["lower cluster-weighted match rate"]);
    experimental["inconclusive"] = json!(true);
    let path = write_json(directory, "experimental-comparison.json", &experimental)?;
    let result = python.run(&["audit-compare", &path, "--fail-on", "regression"], 3)?;
    ensure!(
        result["attribution_allowed"] == true
            && result["inconclusive"] == true
            && result["coverage_degraded"] == true
            && result["regression"] == true,
        "experimental coverage or inconclusive verdict lost: {result}"
    );
    experimental["additional_candidate"][1]["trial_id"] = json!("b2");
    experimental["inconclusive"] = json!(false);
    let path = write_json(directory, "experimental-comparison.json", &experimental)?;
    let result = python.run(&["audit-compare", &path, "--fail-on", "inconclusive"], 3)?;
    ensure!(
        result["independent_trials"] == json!({"baseline": 3, "candidate": 2})
            && result["insufficient_independent_trials"] == true
            && result["attribution_allowed"] == false
            && result["inconclusive"] == true
            && result["regression"].is_null(),
        "experimental comparison accepted repeated trials: {result}"
    );

    let error = python.run(&["diagnose", "capture.mcap"], 2)?;
    ensure!(
        error["error"]
            .as_str()
            .is_some_and(|text| text.contains(".json diagnostic reports")),
        "missing standalone input guidance: {error}"
    );
    Ok(())
}

fn local_engine(root: &Path, python: &Python<'_>, directory: &Path) -> Result<()> {
    let fixture = root.join("benchmark/scenarios/arm_hand_cup_knockover");
    let path = |name| -> Result<String> {
        fixture
            .join(name)
            .canonicalize()?
            .into_os_string()
            .into_string()
            .ok()
            .context("non-UTF-8 benchmark path")
    };
    let baseline = path("baseline.mcap")?;
    let candidate = path("candidate.mcap")?;
    let baseline_config = path("baseline_run.json")?;
    let candidate_config = path("candidate_run.json")?;
    let before = python.run(&["diagnose", &baseline, "--config", &baseline_config], 0)?;
    let after = python.run(&["diagnose", &candidate, "--config", &candidate_config], 0)?;
    let has_timing = |items: &Value| {
        items.as_array().is_some_and(|items| {
            items
                .iter()
                .any(|item| item["code"] == "cross_chain_timing_violated")
        })
    };
    ensure!(
        before["schema"] == "plectrum.report.v1"
            && before["summary"]["pass"] == 1
            && !has_timing(&before["findings"])
            && after["schema"] == "plectrum.report.v1"
            && has_timing(&after["findings"]),
        "local diagnose did not reproduce the timing fault"
    );
    let after_path = write_json(directory, "engine-diagnosis.json", &after)?;
    let routed = python.run(&["diagnose", &after_path], 0)?;
    ensure!(
        routed["triage_route"] == "upstream_request_or_timing",
        "incorrect MCAP report audit: {routed}"
    );

    let compared = python.run(
        &[
            "compare",
            &baseline,
            &candidate,
            "--baseline-config",
            &baseline_config,
            "--candidate-config",
            &candidate_config,
            "--fail-on",
            "regression",
        ],
        3,
    )?;
    ensure!(
        compared["schema"] == "plectrum.compare.v1"
            && compared["tier"] == "strict_replay"
            && compared["gate_failed"] == true
            && has_timing(&compared["new_hard_violations"]),
        "local compare did not trip the replay gate"
    );
    let path = write_json(directory, "engine-comparison.json", &compared)?;
    let audited = python.run(
        &["audit-compare", &path, "--fail-on", "new_hard_violation"],
        3,
    )?;
    ensure!(
        audited["attribution_allowed"] == true
            && audited["inconclusive"] == false
            && audited["regression"] == true
            && has_timing(&audited["new_hard_violations"]),
        "strict replay evidence did not survive standalone audit: {audited}"
    );
    Ok(())
}
