use plectrum_model::{Payload, capture};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const SIDES: [&str; 2] = ["baseline", "candidate"];
const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../benchmark/scenarios/arm_hand_cup_knockover"
);

fn trace(side: &str) -> PathBuf {
    Path::new(FIXTURE).join(format!("{side}.mcap"))
}

fn config(side: &str) -> PathBuf {
    Path::new(FIXTURE).join(format!("{side}_run.json"))
}

fn expected() -> Value {
    serde_json::from_str(include_str!(
        "../../../benchmark/scenarios/arm_hand_cup_knockover/expected_assertions.json"
    ))
    .unwrap()
}

fn assert_diagnosis(report: &Value, expected: &Value, side: &str) {
    let run = &expected[side];
    let both = &expected["both_runs"];
    assert_eq!(report["run_id"], run["run_id"], "{side}");
    for (key, count) in run["summary"].as_object().unwrap() {
        assert_eq!(&report["summary"][key], count, "{side}: {key}");
    }
    let [cycle] = report["cycles"].as_array().unwrap().as_slice() else {
        panic!("{side}: expected one cycle");
    };
    assert_eq!(cycle["status"], run["status"], "{side}");
    let [timing] = cycle["cross_chain"].as_array().unwrap().as_slice() else {
        panic!("{side}: expected one cross-chain result");
    };
    assert_eq!(timing["name"], expected["rule"], "{side}");
    assert_eq!(timing["status"], run["status"], "{side}");
    assert_eq!(timing["min_margin_ns"], expected["min_margin_ns"], "{side}");
    assert_eq!(timing["t_first_ns"], run["hand_first_closed_ns"], "{side}");
    assert_eq!(timing["t_second_ns"], run["arm_first_lift_ns"], "{side}");
    assert_eq!(
        timing["measured_margin_ms"].as_f64().unwrap(),
        run["observed_lead_ns"].as_f64().unwrap() / 1e6,
        "{side}"
    );

    // The report exposes the two rule milestones. Read the upstream policy
    // publication directly from the same capture to verify the injected delay.
    let threshold = report["cross_chain_rules"][0]["first_threshold"]
        .as_f64()
        .unwrap();
    let mut first_request_ns = None;
    capture::read_mcap(fs::File::open(trace(side)).unwrap(), |manifest, obs| {
        if manifest.streams[&obs.id.stream_id].name == "hand_policy"
            && matches!(obs.payload, Payload::ScalarF64(value) if value >= threshold)
        {
            first_request_ns = Some(
                first_request_ns.map_or(obs.t_source_ns, |time: i64| time.min(obs.t_source_ns)),
            );
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(
        first_request_ns,
        run["policy_first_request_ns"].as_i64(),
        "{side}"
    );

    let limiter = &both["hand_limiter"];
    let limiter_stream = report["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "hand_limiter")
        .unwrap();
    assert_eq!(
        limiter_stream["contract"]["r_max"],
        json!([limiter["rate_max_rad_per_s"]]),
        "{side}"
    );
    let stats = &report["coverage"]["streams"]["hand_limiter"];
    assert_eq!(
        stats["explained_by_contract"], limiter["explained_by_contract"],
        "{side}"
    );
    assert_eq!(
        stats["contract_violations"], limiter["violation_count"],
        "{side}"
    );
    assert!(
        stats["by_design_samples"].as_u64().unwrap()
            >= limiter["min_by_design_samples"].as_u64().unwrap(),
        "{side}: {stats}"
    );

    let findings = report["findings"].as_array().unwrap();
    for code in run["required_finding_codes"].as_array().unwrap() {
        assert!(
            findings.iter().any(|f| &f["code"] == code),
            "{side}: missing {code}"
        );
    }
    for code in [
        &run["forbidden_finding_codes"],
        &both["forbidden_finding_codes"],
    ]
    .into_iter()
    .flat_map(|codes| codes.as_array().unwrap())
    {
        assert!(
            findings.iter().all(|f| &f["code"] != code),
            "{side}: unexpected {code}"
        );
    }
    assert_eq!(report["root_cause"], Value::Null, "{side}");
    for finding in findings {
        assert_eq!(finding["root_cause"], Value::Null, "{side}");
        for interval in finding["frontier"].as_array().unwrap() {
            assert!(
                !both["forbidden_fault_sources"]
                    .as_array()
                    .unwrap()
                    .contains(&interval["first_failing_stage"]),
                "{side}: {interval}"
            );
        }
    }
}

fn assert_comparison(report: &Value, expected: &Value) {
    let compare = &expected["compare"];
    for key in [
        "schema",
        "tier",
        "attribution_allowed",
        "coverage_degraded",
        "fail_on",
    ] {
        assert_eq!(report[key], compare[key], "{key}");
    }
    assert_eq!(report["inconclusive"], false);
    assert_eq!(report["regression"], true);
    assert_eq!(report["gate_failed"], true);
    assert_eq!(report["earliest_differing_stage"], "hand_policy");
    let [pair] = report["paired_cycles"].as_array().unwrap().as_slice() else {
        panic!("expected one paired cycle");
    };
    let transition = &compare["status_transition"];
    assert_eq!(pair["baseline_status"], transition[0]);
    assert_eq!(pair["candidate_status"], transition[1]);
    assert_eq!(
        pair["transition"],
        format!(
            "{} -> {}",
            transition[0].as_str().unwrap(),
            transition[1].as_str().unwrap()
        )
    );
    assert!(
        report["new_hard_violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| {
                v["code"] == "cross_chain_timing_violated" && v["rule"] == expected["rule"]
            })
    );
}

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_plectrum"))
}

fn cli_json(command: &mut Command, code: i64) -> Value {
    let out = command.output().unwrap();
    assert_eq!(
        out.status.code().map(i64::from),
        Some(code),
        "{command:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn cli_diagnosis_and_regression_gate() {
    let expected = expected();
    for side in SIDES {
        let report = cli_json(
            cli()
                .arg("diagnose")
                .arg(trace(side))
                .arg("--config")
                .arg(config(side)),
            0,
        );
        assert_diagnosis(&report, &expected, side);
    }
    let junit = std::env::current_exe().unwrap().with_file_name(format!(
        "removable-cup-knockover-{}-{}.xml",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let report = cli_json(
        cli()
            .arg("compare")
            .arg(trace("baseline"))
            .arg(trace("candidate"))
            .arg("--baseline-config")
            .arg(config("baseline"))
            .arg("--candidate-config")
            .arg(config("candidate"))
            .arg("--fail-on")
            .arg(expected["compare"]["fail_on"].as_str().unwrap())
            .arg("--junit")
            .arg(&junit),
        expected["compare"]["exit_code"].as_i64().unwrap(),
    );
    assert_comparison(&report, &expected);
    let xml = fs::read_to_string(&junit).unwrap();
    let _ = fs::remove_file(&junit);
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let suite = doc.root_element();
    assert!(suite.has_tag_name("testsuite"));
    assert_eq!(suite.attribute("failures"), Some("1"));
    let failure = suite
        .children()
        .find(|node| node.has_tag_name("testcase"))
        .unwrap()
        .children()
        .find(|node| node.has_tag_name("failure"))
        .unwrap();
    assert_eq!(failure.attribute("message"), Some("Regression gate failed"));
    assert!(
        failure
            .text()
            .unwrap()
            .contains("cross_chain_timing_violated")
    );
}

#[test]
fn mcp_diagnosis_and_regression_gate() {
    let expected = expected();
    let mut child = cli()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize",
        "params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"test","version":"1"},"capabilities":{}}})).unwrap();
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .unwrap();
    let mut call = |id, name, arguments| {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}})
        )
        .unwrap();
    };
    for (id, side) in (2..).zip(SIDES) {
        call(
            id,
            "plectrum_diagnose",
            json!({"trace":trace(side),"config":config(side)}),
        );
    }
    call(
        4,
        "plectrum_compare",
        json!({
            "baseline":trace("baseline"),"candidate":trace("candidate"),
            "baseline_config":config("baseline"),"candidate_config":config("candidate"),
            "fail_on":expected["compare"]["fail_on"]
        }),
    );
    drop(input);

    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let replies: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 4);
    for (id, response) in (1..).zip(&replies) {
        assert_eq!(response["jsonrpc"], "2.0");
        assert_eq!(response["id"], id);
    }
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    let tool_report = |id: usize, gate_failed| {
        let result = &replies[id - 1]["result"];
        assert_eq!(result["content"][0]["type"], "text", "{result}");
        assert_eq!(result["isError"], gate_failed, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    for (id, side) in (2..).zip(SIDES) {
        assert_diagnosis(&tool_report(id, false), &expected, side);
    }
    assert_comparison(&tool_report(4, true), &expected);
}

#[test]
fn foxglove_overlay_preserves_the_trace_and_pairs_events_with_logs() {
    let input = trace("candidate");
    let before = fs::read(&input).unwrap();
    let path = std::env::current_exe().unwrap().with_file_name(format!(
        "removable-cup-{}.plectrum-overlay.mcap",
        std::process::id()
    ));
    let diagnose = |out: &Path| {
        cli()
            .arg("diagnose")
            .arg(&input)
            .arg("--foxglove-overlay")
            .arg(out)
            .output()
            .unwrap()
    };
    let first = diagnose(&path);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let report: Value = serde_json::from_slice(&first.stdout).unwrap();
    let data = fs::read(&path).unwrap();
    let summary = mcap::Summary::read(&data).unwrap().unwrap();
    assert_eq!(summary.channels.len(), 2);
    assert!(
        summary
            .chunk_indexes
            .iter()
            .all(|chunk| chunk.compression.is_empty())
    );
    let mut events = vec![];
    let mut logs = vec![];
    let mut span = false;
    let mut by_design = false;
    for msg in mcap::MessageStream::new(&data).unwrap() {
        let msg = msg.unwrap();
        let schema = msg.channel.schema.as_ref().unwrap();
        let spec: Value = serde_json::from_slice(&schema.data).unwrap();
        let value: Value = serde_json::from_slice(&msg.data).unwrap();
        assert_eq!(msg.channel.message_encoding, "json");
        assert_eq!(schema.encoding, "jsonschema");
        assert_eq!(spec["title"], schema.name);
        for key in spec["required"].as_array().unwrap() {
            assert!(value.get(key.as_str().unwrap()).is_some());
        }
        assert_eq!(msg.log_time, msg.publish_time);
        assert_eq!(
            value["timestamp"],
            json!({"sec":msg.log_time/1_000_000_000,"nsec":msg.log_time%1_000_000_000})
        );
        match msg.channel.topic.as_str() {
            "/plectrum/events" => {
                assert_eq!(schema.name, "foxglove.Event");
                assert_eq!(value["timestamp"], value["start_time"]);
                let metadata: std::collections::BTreeMap<_, _> = value["metadata"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|kv| (kv["key"].as_str().unwrap(), kv["value"].as_str().unwrap()))
                    .collect();
                for key in [
                    "run_id",
                    "cycle_id",
                    "stage",
                    "code",
                    "frontier",
                    "explained_by_contract",
                    "value_origin",
                    "association_basis",
                ] {
                    assert!(metadata.contains_key(key));
                }
                assert_eq!(metadata["run_id"], report["run_id"]);
                if metadata["code"] == "cross_chain_timing_violated" {
                    assert_eq!(msg.log_time, 250_000_000);
                    if value["duration"]["nsec"] == 50_000_000 {
                        assert_eq!(value["end_time"]["nsec"], 300_000_000);
                        assert!(metadata["detail"].contains("hand_closed_before_arm_lift"));
                        span = true;
                    }
                }
                if metadata["stage"] == "hand_limiter" {
                    assert_eq!(metadata["code"], "by_design");
                    assert_eq!(metadata["explained_by_contract"], "true");
                    by_design = true;
                }
                events.push((msg.sequence, msg.log_time));
            }
            "/plectrum/log" => {
                assert_eq!(schema.name, "foxglove.Log");
                assert!(value["message"].as_str().unwrap().contains("v2_candidate"));
                logs.push((msg.sequence, msg.log_time));
            }
            other => panic!("unexpected topic {other}"),
        }
    }
    assert!(span && by_design);
    assert_eq!(
        events.len(),
        report["findings"].as_array().unwrap().len() + 2
    );
    assert_eq!(events, logs);
    for output in [&path, &input] {
        let refused = diagnose(output);
        assert_eq!(refused.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&refused.stderr).contains("refusing overwrite"));
    }
    assert_eq!(fs::read(&path).unwrap(), data);
    assert_eq!(fs::read(&input).unwrap(), before);
}
