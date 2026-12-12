use plectrum_py::plectrum_py as extension;
use pyo3::{ffi::c_str, prelude::*, types::IntoPyDict};
use std::{ffi::CStr, sync::Once};

fn run_python(script: &CStr) {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| pyo3::append_to_inittab!(extension));
    Python::with_gil(|py| {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/../../benchmark/scenarios");
        let globals = [("fixtures", fixtures)].into_py_dict(py).unwrap();
        if let Err(error) = py.run(script, Some(&globals), None) {
            error.print(py);
            panic!("Python SDK assertions failed");
        }
    });
}

#[test]
fn diagnoses_vla_label_audit_episodes() {
    run_python(c_str!(
        r#"
import json
from pathlib import Path
import plectrum_py

scenario = Path(fixtures) / "vla_action_clipping_dirty_labels"
expected = json.loads((scenario / "expected_assertions.json").read_text(encoding="utf-8"))
for episode in ("clean_episode", "clipped_dirty_label_episode", "fault_overspeed_episode"):
    truth = expected[episode]
    trace = str(scenario / f"{episode}.mcap")
    report = plectrum_py.diagnose(trace)
    assert isinstance(report, dict) and report["run_id"] == episode
    assert report["capture_complete"] is truth["capture_complete"], episode
    streams = report["coverage"]["streams"]
    for key, value in truth["safety_limiter"].items():
        assert streams["safety_limiter"][key] == value, (episode, key, streams["safety_limiter"][key])
    assert all(item["seq_gaps"] == 0 for item in streams.values()), episode

    cycle, = report["cycles"]
    assert cycle["status"] == truth["cycle_status"], (episode, cycle)
    assert report["summary"][truth["cycle_status"]] == 1, episode
    command = cycle["command"]
    assert command["missing"] == 0, episode
    assert command["tracking"] == truth["command_tracking"], (episode, command)
    error, = command["max_abs_error"]
    assert abs(error - truth["max_command_error_rad"]) < 1e-12, (episode, error)

    findings = [
        {key: item[key] for key in ("code", "stage", "explained_by_contract")}
        for item in report["findings"]
    ]
    assert findings == truth["findings"], (episode, findings)
"#
    ));
}

#[test]
fn compares_arm_hand_replay_and_applies_gate() {
    run_python(c_str!(
        r#"
from pathlib import Path
import plectrum_py

scenario = Path(fixtures) / "arm_hand_cup_knockover"
baseline, candidate = (str(scenario / name) for name in ("baseline.mcap", "candidate.mcap"))
report = plectrum_py.compare(baseline, candidate, fail_on="regression")
assert report["gate_failed"] is True
assert report["tier"] == "strict_replay"
assert report["earliest_differing_stage"] == "hand_policy"

markdown = plectrum_py.compare(
    baseline, candidate,
    baseline_config=str(scenario / "baseline_run.json"),
    candidate_config=str(scenario / "candidate_run.json"),
    fail_on="regression", format="md",
)
assert isinstance(markdown, str) and "strict_replay" in markdown and "FAILED" in markdown
"#
    ));
}

#[test]
fn inspects_and_renders_reports_and_maps_errors() {
    run_python(c_str!(
        r#"
from pathlib import Path
import plectrum_py

trace = str(Path(fixtures) / "vla_action_clipping_dirty_labels" / "clean_episode.mcap")
report = plectrum_py.inspect(trace, config=None)
assert isinstance(report, dict) and report["capture_complete"] is True
streams = report["coverage"]["streams"]
assert [streams[name]["samples"] for name in ("target", "safety_limiter", "command")] == [9, 180, 180]
assert "stage_contract" not in report["coverage"]["executable_criteria"]
assert plectrum_py.diagnose(trace, format="md").startswith('# Plectrum')

demo = plectrum_py.demo()
assert isinstance(demo, dict) and demo["run_id"] == "synthetic-multirate"
assert plectrum_py.demo(format="md").startswith('# Plectrum')

for html in (
    plectrum_py.diagnose(trace, format="html"),
    plectrum_py.compare(trace, trace, format="html"),
    plectrum_py.demo(format="html"),
):
    assert isinstance(html, str) and html.lower().startswith("<!doctype html>")
    assert "</html>" in html and '<script src=' not in html

def raises(expected, function, *args, **kwargs):
    try:
        function(*args, **kwargs)
    except expected:
        return
    raise AssertionError(f"{function.__name__} did not raise {expected.__name__}")

raises(ValueError, plectrum_py.diagnose, trace, format="xml")
raises(ValueError, plectrum_py.compare, trace, trace, format="xml")
raises(ValueError, plectrum_py.compare, trace, trace, fail_on="invalid")
raises(ValueError, plectrum_py.demo, format="xml")
raises(RuntimeError, plectrum_py.inspect, trace + ".missing.mcap")
"#
    ));
}
