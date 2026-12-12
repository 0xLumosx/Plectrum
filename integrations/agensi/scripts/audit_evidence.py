"""Audit reported evidence and route follow-up checks with Python 3.11+."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

REPORT = "plectrum.report.v1"
COMPARE = "plectrum.compare.v1"
POLICIES = ("regression", "coverage_drop", "new_hard_violation", "inconclusive")
RAW = (".mcap", ".csv", ".jsonl")
TIMING = "cross_chain_timing_violated"
HARD_CODES = {"contract_overspeed", "contract_out_of_bounds",
              "contract_unexplained_deviation"}
STATUSES = ("pass", "fail", "inconclusive")
LOSS_FIELDS = ("seq_gaps", "late", "evicted", "ambiguous", "missing")
NEXT = {
    "hardware_vendor_tool": "Replay the same command and record device feedback in the vendor tool.",
    "upstream_request_or_timing": "Keep the limiter intact. Compare request, command and trigger timing.",
    "stage_contract_or_tracking_fault": "Replay with parent IDs, the active contract and native-rate stage I/O.",
    "evidence_insufficient": "Repeat the interval with a finalized ledger and explicit parent IDs.",
}


def obj(value):
    if not isinstance(value, dict):
        raise ValueError("expected a JSON object")
    return value


def records(value):
    if not isinstance(value, list):
        raise ValueError("expected an array of JSON objects")
    return [obj(item) for item in value]


def count(data, key):
    value = data.get(key, 0)
    if type(value) is not int or value < 0:
        raise ValueError(f"{key} must be a nonnegative integer")
    return value


def status(data):
    value = data.get("status", "inconclusive")
    if value not in STATUSES:
        raise ValueError("status must be pass, fail or inconclusive")
    return value


def invalid_number(value):
    raise ValueError(f"invalid JSON number: {value}")


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8"), parse_constant=invalid_number)


def capture_gaps(report):
    complete = report.get("capture_complete")
    truncated = report.get("container_truncated")
    if (complete is not None and type(complete) is not bool
            or truncated is not None and type(truncated) is not bool):
        raise ValueError("invalid capture flags")
    issues = []
    if "capture_complete" not in report:
        issues.append("capture completeness unknown")
    if complete is False:
        issues.append("capture_complete=false")
    if truncated is not False:
        issues.append("container_truncated" if truncated else "container status unknown")
    health = report.get("capture_health")
    if health is None:
        if complete:
            issues.append("capture ledger missing")
        return issues
    health = obj(health)
    if health.get("finalized") is not True:
        issues.append("capture ledger not finalized")
    for key in ("unattributed_drops", "rejected_frames"):
        if key not in health or count(health, key):
            issues.append(f"capture ledger: {key} is nonzero or unknown")
    streams = records(health.get("streams", []))
    if not streams:
        issues.append("capture ledger has no streams")
    for stream in streams:
        name = stream.get("name", "unnamed stream")
        for source, dest in (("produced", "consumed"), ("consumed", "persisted")):
            keys = (f"{source}_count", f"{dest}_count")
            if any(key not in stream for key in keys) or count(stream, keys[0]) != count(stream, keys[1]):
                issues.append(f"{name}: {source}–{dest} gap or unknown count")
        if "seq_gaps" not in stream or stream["seq_gaps"] or count(stream, "probe_dropped_count"):
            issues.append(f"{name}: sequence gaps or probe drops")
    return issues


def evidence_issues(node, path, issues):
    if isinstance(node, list):
        for index, item in enumerate(node):
            evidence_issues(item, f"{path}[{index}]", issues)
    if not isinstance(node, dict):
        return
    basis = node.get("association_basis")
    if ("value_origin" in node or "association_basis" in node) and (
        node.get("value_origin") not in ("observed", "derived")
        or basis not in ("explicit", "inferred", "single_stream", "unavailable")
    ):
        issues.append(f"{path}: invalid evidence labels")
    causal_claim = node.get("same_source_causality") is True or node.get("causal_attribution") is True
    if causal_claim:
        basis = obj(node.get("evidence") or node).get("association_basis")
    if (causal_claim and basis != "explicit") or node.get("root_cause") is not None:
        issues.append(f"{path}: unsupported causal claim")
    if any(node.get(key) is not None for key in
           ("delta_ms", "delay_ms", "latency_ms", "measured_margin_ms", "deficit_ms")):
        bound = node.get("uncertainty_ns", node.get("clock_uncertainty_ns"))
        if type(bound) is not int or bound < 0:
            issues.append(f"{path}: timing measure lacks clock uncertainty")
    for key, value in node.items():
        evidence_issues(value, f"{path}.{key}", issues)


def report_parts(report):
    report = obj(report)
    if report.get("schema") not in (REPORT, None):
        raise ValueError("expected a plectrum.report.v1 report or a stages object")
    coverage = obj(report.get("coverage", {}))
    stages = obj(report.get("stages", coverage.get("streams", {})))
    if "cycles" in report:
        cycles = records(report["cycles"])
    elif "stages" in report and "command" in stages:
        cycles = [{"command": obj(stages["command"]),
                   "feedback": {name: obj(stage) for name, stage in stages.items()
                                if obj(stage).get("role") == "feedback"},
                   "cross_chain": report.get("cross_chain", []),
                   "grasp_success": report.get("grasp_success"),
                   "external_outcome_evidence": report.get("external_outcome_evidence")}]
    else:
        raise ValueError("report requires cycles or stages.command")
    return coverage, stages, cycles, records(report.get("findings", []))


def audit_report(report):
    coverage, stages, cycles, findings = report_parts(report)
    gaps = capture_gaps(report)
    issues = []
    evidence_issues(report, "report", issues)
    faults, limited = set(), set()
    for name, stage in stages.items():
        stage = obj(stage)
        if any(count(stage, key) for key in LOSS_FIELDS):
            gaps.append(f"{name}: incomplete stream coverage")
        if "contract_violations" not in stage:
            gaps.append(f"{name}: contract status unknown")
        elif count(stage, "contract_violations"):
            faults.add(name)
        elif stage.get("explained_by_contract") is True:
            limited.add(name)
        elif stage.get("role") != "feedback" and stage.get("status") == "fail":
            faults.add(name)
    if not stages:
        gaps.append("stage contract coverage missing")
    if not cycles or count(coverage, "interrupted_cycles"):
        gaps.append("cycle evidence incomplete")

    feedback_fail, feedback_names = set(), set()
    timing_fail = False
    grasp = []
    commands = []
    for cycle in cycles:
        command = obj(cycle.get("command", {}))
        commands.append(status(command))
        if (cycle.get("status") == "inconclusive" or cycle.get("reference_valid") is False
                or commands[-1] == "inconclusive" or count(command, "missing")):
            gaps.append("command or cycle evidence incomplete")
        for name, metrics in obj(cycle.get("feedback", {})).items():
            feedback_names.add(name)
            verdict = status(obj(metrics))
            if verdict == "inconclusive" or count(metrics, "missing"):
                gaps.append(f"{name}: feedback evidence incomplete")
            if verdict == "fail":
                feedback_fail.add(name)
        timings = records(cycle.get("cross_chain", []))
        for rule in records(report.get("cross_chain_rules", [])):
            if not any(timing.get("name") == rule.get("name") for timing in timings):
                gaps.append("declared cross-chain rule has no result")
        for timing in timings:
            bound = timing.get("uncertainty_ns", timing.get("clock_uncertainty_ns"))
            verdict = status(timing)
            if verdict == "inconclusive" or type(bound) is not int or bound < 0:
                gaps.append("cross-chain timing requires milestones and clock uncertainty")
            timing_fail |= verdict == "fail"
        outcome = cycle.get("grasp_success")
        if outcome is not None and type(outcome) is not bool:
            raise ValueError("grasp_success must be boolean or null")
        external = cycle.get("external_outcome_evidence", report.get("external_outcome_evidence"))
        if outcome is not None and not external:
            issues.append("grasp_success lacks external outcome evidence")
            outcome = None
        grasp.append({"cycle_id": cycle.get("cycle_id"), "grasp_success": outcome})

    for finding in findings:
        code = finding.get("code")
        timing_fail |= code == TIMING
        stage = finding.get("stage")
        if code in HARD_CODES and stage:
            faults.add(stage)
        if finding.get("explained_by_contract") is True:
            continue
        basis = obj(finding.get("evidence") or {}).get("association_basis")
        for interval in records(finding.get("frontier", [])):
            first = interval.get("first_failing_stage")
            if not first or first in feedback_names or stages.get(first, {}).get("role") == "feedback":
                continue
            if interval.get("unobserved_stages") or basis != "explicit":
                gaps.append(f"{first}: frontier requires observed stages and explicit parent IDs")
            else:
                faults.add(first)
    if timing_fail and not any(cycle.get("cross_chain") for cycle in cycles):
        gaps.append("cross-chain violation lacks comparable timing evidence")

    if gaps or issues:
        route = "evidence_insufficient"
    elif faults:
        route = "stage_contract_or_tracking_fault"
    elif limited:
        route = "upstream_request_or_timing"
    elif not timing_fail and feedback_fail and set(commands) == {"pass"}:
        route = "hardware_vendor_tool"
    elif timing_fail or "fail" in commands or any(c.get("status") == "fail" for c in cycles):
        route = "evidence_insufficient"
        gaps.append("reported failure cannot be localized from the supplied evidence")
    else:
        route = None

    next_check = NEXT.get(route)
    if route == "evidence_insufficient":
        if any("clock uncertainty" in item for item in gaps + issues):
            next_check = "Record both milestones on one monotonic clock or supply a measured offset bound."
        elif any("grasp_success" in item for item in issues):
            next_check = "Record an independent object outcome while preserving command and feedback."
    return {"mode": "standalone", "triage_route": route, "capture_gaps": sorted(set(gaps)),
            "evidence_issues": sorted(set(issues)), "stages_to_check": sorted(faults),
            "contract_explained_stages": sorted(limited), "feedback_failures": sorted(feedback_fail),
            "cross_chain_timing_violated": timing_fail, "grasp_outcomes": grasp,
            "next_check": next_check, "root_cause": None}


def trials(value):
    runs = value if isinstance(value, list) else [value]
    if not runs:
        raise ValueError("each side requires at least one report")
    ids = set()
    for run in runs:
        identity = obj(run).get("trial_id")
        if identity is not None and not isinstance(identity, str):
            raise ValueError("trial_id must be a string")
        if identity and identity.strip():
            ids.add(identity.strip())
    return runs, ids


def coverage_profile(runs):
    evaluable = total = 0
    streams = {}
    capture_issues = set()
    seen = set()
    for run in runs:
        key = json.dumps(run, sort_keys=True)
        if key in seen:
            continue
        seen.add(key)
        coverage, stages, cycles, _ = report_parts(run)
        targets = count(coverage, "targets")
        summary = obj(run.get("summary", {}))
        fallback = sum(status(cycle) != "inconclusive" for cycle in cycles)
        n = count(summary, "evaluable") if "evaluable" in summary else fallback
        evaluable += n
        total += max(len(cycles), n + count(summary, "inconclusive"))
        capture_issues.update(capture_gaps(run))
        for name, stage in stages.items():
            samples, matched, possible, losses = streams.get(name, (0, 0, 0, 0))
            observed = count(stage, "samples")
            streams[name] = (samples + observed, matched + count(stage, "matched"),
                             possible + (targets or observed),
                             losses + sum(count(stage, field) for field in LOSS_FIELDS))
    return evaluable, total, streams, capture_issues


def coverage_issues(left, right, strict):
    a, a_total, a_streams, a_capture = coverage_profile(left)
    b, b_total, b_streams, b_capture = coverage_profile(right)
    issues = sorted(b_capture - a_capture)
    if a_total and (not b_total or b * a_total < a * b_total or (strict and b < a)):
        issues.append(f"evaluable cycles: {a}/{a_total} to {b}/{b_total}")
    for name, (samples, matched, possible, losses) in sorted(a_streams.items()):
        if samples == 0:
            continue
        after, matched_after, possible_after, losses_after = b_streams.get(name, (0, 0, 0, 0))
        if (after == 0 or matched_after * possible < matched * possible_after
                or losses_after * samples > losses * after or (strict and after < samples)):
            issues.append(f"{name}: reduced stream coverage")
    return issues


def audit_compare(first, second, minimum, policy):
    comparison = {}
    if second is None:
        comparison = obj(first)
        if comparison.get("schema") != COMPARE:
            raise ValueError("provide a compare report or both baseline and candidate reports")
        first, second = comparison.get("baseline"), comparison.get("candidate")
    left, a_ids = trials(first)
    right, b_ids = trials(second)
    # Diagnosis reports omit the lossless replay identities.
    a, b = left[0], right[0]
    root = a.get("root_input_sha256")
    strict = (comparison.get("tier") in ("strict_replay", "StrictReplay")
              and comparison.get("attribution_allowed") is True
              and len(left) == len(right) == 1 and len(a_ids) == 1 and a_ids == b_ids
              and isinstance(root, str) and len(root) == 64
              and all(char in "0123456789abcdef" for char in root)
              and root == b.get("root_input_sha256")
              and bool(a.get("cycle_input_sha256"))
              and a["cycle_input_sha256"] == b.get("cycle_input_sha256"))
    issues = coverage_issues(left, right, strict)
    issues = sorted(set(issues + comparison.get("coverage_issues", [])))
    degraded = bool(issues) or comparison.get("coverage_degraded") is True
    hard = records(comparison.get("new_hard_violations", [])) if strict else []
    inconclusive = not strict or comparison.get("inconclusive") is True
    regression = (degraded or bool(hard) or comparison.get("regression") is True) if strict else None
    gate = {"regression": inconclusive or regression is True or degraded,
            "coverage_drop": degraded, "new_hard_violation": bool(hard),
            "inconclusive": inconclusive}.get(policy, False)
    return {"mode": "standalone", "tier": "strict_replay" if strict else "descriptive_comparison",
            "attribution_allowed": strict and not inconclusive,
            "independent_trials": {"baseline": len(a_ids), "candidate": len(b_ids)},
            "min_trials": minimum,
            "insufficient_independent_trials": not strict and min(len(a_ids), len(b_ids)) < minimum,
            "coverage_degraded": degraded, "coverage_issues": issues,
            "new_hard_violations": hard, "inconclusive": inconclusive, "regression": regression,
            "fail_on": policy, "gate_failed": gate}


def demo():
    report = {"schema": REPORT, "trial_id": "synthetic-one", "capture_complete": None,
              "container_truncated": False,
              "stages": {"command": {"status": "pass", "contract_violations": 0},
                         "hand_limiter": {"contract_violations": 0, "explained_by_contract": True}},
              "cross_chain": [{"status": "fail", "measured_margin_ms": -50, "uncertainty_ns": 0}]}
    return {"mode": "standalone", "report": report, "audit": audit_report(report),
            "comparison": audit_compare(report, report, 3, "regression")}


def delegate(paths, action, options):
    if any(Path(path).suffix.lower() not in RAW for path in paths):
        raise ValueError("supply diagnostic JSON reports or raw MCAP, CSV or JSONL traces")
    binary = None
    if os.environ.get("PLECTRUM_DISABLE_LOCAL_BIN") != "1":
        binary = shutil.which("plectrum")
    if not binary:
        raise ValueError("local engine unavailable; standalone mode accepts .json diagnostic reports")
    command = [binary, "--format", "json", action, *map(os.path.abspath, paths)]
    for flag, value in options:
        if value is not None:
            command.extend([flag, value if flag == "--fail-on" else os.path.abspath(value)])
    try:
        result = subprocess.run(command, check=False, capture_output=True, text=True)
    except OSError as error:
        print(json.dumps({"error": str(error)}))
        return 1
    sys.stdout.write(result.stdout)
    sys.stderr.write(result.stderr)
    return result.returncode


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("demo")
    commands.add_parser("audit-report").add_argument("trace")
    diagnose = commands.add_parser("diagnose")
    diagnose.add_argument("trace")
    diagnose.add_argument("--config")
    for action in ("audit-compare", "compare"):
        cmd = commands.add_parser(action)
        cmd.add_argument("baseline")
        cmd.add_argument("candidate", nargs="?" if action == "audit-compare" else None)
        cmd.add_argument("--fail-on", choices=POLICIES)
        if action == "audit-compare":
            cmd.add_argument("--min-trials", type=int, default=3)
        else:
            cmd.add_argument("--baseline-config")
            cmd.add_argument("--candidate-config")
    return parser.parse_args()


def main():
    args = arguments()
    try:
        if sys.version_info < (3, 11):
            raise ValueError("Python 3.11 or later is required")
        if args.action == "demo":
            result = demo()
        elif args.action in ("audit-report", "diagnose"):
            if args.action == "diagnose" and Path(args.trace).suffix.lower() != ".json":
                return delegate([args.trace], "diagnose", [("--config", args.config)])
            result = audit_report(read(args.trace))
        else:
            if args.action == "compare" and not all(
                Path(path).suffix.lower() == ".json" for path in (args.baseline, args.candidate)
            ):
                return delegate([args.baseline, args.candidate], "compare", [
                    ("--baseline-config", args.baseline_config), ("--candidate-config", args.candidate_config),
                    ("--fail-on", args.fail_on)])
            minimum = getattr(args, "min_trials", 3)
            if minimum < 1:
                raise ValueError("--min-trials must be positive")
            candidate = read(args.candidate) if args.candidate else None
            if args.candidate and candidate is None:
                raise ValueError("candidate report must be an object or an array")
            result = audit_compare(read(args.baseline), candidate, minimum, args.fail_on)
        print(json.dumps(result, sort_keys=True, allow_nan=False))
        return 3 if result.get("gate_failed") else 0
    except (OSError, ValueError, TypeError, RecursionError) as error:
        print(json.dumps({"mode": "standalone", "error": str(error)}))
        return 2


if __name__ == "__main__":
    sys.exit(main())
