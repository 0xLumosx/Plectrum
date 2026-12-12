"""Audit Plectrum evidence with Python 3.9+."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

REPORT = "plectrum.report.v1"
COMPARE = "plectrum.compare.v1"
EXPERIMENTAL = "experimental_trial_comparison"
POLICIES = ("regression", "coverage_drop", "new_hard_violation", "inconclusive")
RAW = (".mcap", ".csv", ".jsonl")
TIMING = "cross_chain_timing_violated"
HARD_CODES = {"contract_overspeed", "contract_out_of_bounds",
              "contract_unexplained_deviation"}
STATUSES = ("pass", "fail", "inconclusive")
LOSS_FIELDS = ("seq_gaps", "late", "evicted", "ambiguous", "missing")
NEXT = {
    "hardware_vendor_tool": "Use actuation-fault-triage before vendor diagnostics.",
    "upstream_request_or_timing": "Keep limits. Compare request, command and trigger timing.",
    "stage_contract_or_tracking_fault": "Replay with contract, parents and native-rate I/O.",
    "evidence_insufficient": "Recapture with a sealed ledger and parent IDs.",
}


def obj(value):
    if not isinstance(value, dict):
        raise ValueError("expected JSON object")
    return value


def records(value):
    if not isinstance(value, list):
        raise ValueError("expected JSON array")
    return [obj(item) for item in value]


def count(data, key):
    value = data.get(key, 0)
    if type(value) is not int or value < 0:
        raise ValueError(f"{key}: expected nonnegative integer")
    return value


def status(data, key="status"):
    value = data.get(key)
    if value is None:
        return "inconclusive"
    if value not in STATUSES:
        raise ValueError(f"invalid status: {value}")
    return value


def invalid_number(value):
    raise ValueError(f"invalid JSON number: {value}")


def read(path):
    return json.loads(Path(path).read_text(encoding="utf-8"), parse_constant=invalid_number)


def capture_gaps(report):
    complete, truncated = report.get("capture_complete"), report.get("container_truncated")
    if any(x is not None and type(x) is not bool for x in (complete, truncated)):
        raise ValueError("invalid capture flags")
    lost = complete is False or truncated is True
    gaps = set()
    if lost or "capture_complete" not in report or truncated is None:
        gaps.add("incomplete or unknown capture")
    ledger = report.get("capture_health")
    if ledger is None:
        if complete:
            gaps.add("missing ledger")
        return gaps, lost
    streams = records(obj(ledger).get("streams", []))
    if ledger.get("finalized") is not True or not streams:
        gaps.add("empty or unfinalized ledger")
    for key in ("unattributed_drops", "rejected_frames"):
        if key not in ledger or count(ledger, key):
            gaps.add(key)
            lost |= key in ledger
    for stream in streams:
        name = stream.get("name", "unnamed")
        keys = ("produced_count", "consumed_count", "persisted_count")
        if not all(k in stream for k in keys) or stream.get("seq_gaps") is None:
            gaps.add(f"{name}: incomplete ledger")
        if (len({count(stream, k) for k in keys if k in stream}) > 1
                or stream.get("seq_gaps") or count(stream, "probe_dropped_count")):
            gaps.add(f"{name}: count gap or dropped samples")
            lost = True
    return gaps, lost


def has_uncertainty(data):
    bound = data.get("uncertainty_ns", data.get("clock_uncertainty_ns"))
    return type(bound) is int and bound >= 0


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
        issues.add(f"{path}: invalid evidence labels")
    causal = node.get("same_source_causality") is True or node.get("causal_attribution") is True
    if causal:
        basis = obj(node.get("evidence") or node).get("association_basis")
    if (causal and basis != "explicit") or node.get("root_cause") is not None:
        issues.add(f"{path}: unsupported causal claim")
    times = ("delta_ms", "delay_ms", "latency_ms", "measured_margin_ms", "deficit_ms")
    if not has_uncertainty(node) and any(node.get(key) is not None for key in times):
        issues.add(f"{path}: timing lacks clock uncertainty")
    for key, value in node.items():
        evidence_issues(value, f"{path}.{key}", issues)


def report_parts(report):
    if obj(report).get("schema") not in (REPORT, None):
        raise ValueError(f"expected {REPORT} or stages")
    coverage = obj(report.get("coverage", {}))
    stages = obj(report.get("stages", coverage.get("streams", {})))
    for stage in stages.values():
        obj(stage)
    if "cycles" not in report and "stages" in report and "command" in stages:
        feedback = {name: s for name, s in stages.items() if s.get("role") == "feedback"}
        cycles = [{
            "command": stages["command"], "feedback": feedback,
            "cross_chain": report.get("cross_chain", []), "grasp_success": report.get("grasp_success"),
        }]
    else:
        cycles = records(report.get("cycles"))
    return coverage, stages, cycles, records(report.get("findings", []))


def audit_report(report):
    coverage, stages, cycles, findings = report_parts(report)
    gaps, lost = capture_gaps(report)
    issues, faults, limited, tracking = set(), set(), set(), set()
    evidence_issues(report, "report", issues)
    hard = False
    for name, stage in stages.items():
        if any(count(stage, k) for k in LOSS_FIELDS):
            gaps.add(f"{name}: incomplete coverage")
            lost |= bool(count(stage, "seq_gaps"))
        clipped = count(stage, "by_design_samples")
        if "contract_violations" not in stage:
            gaps.add(f"{name}: unknown contract")
        elif count(stage, "contract_violations"):
            faults.add(name)
            hard = True
        elif stage.get("explained_by_contract") is True and clipped:
            limited.add(name)
        elif clipped or stage.get("explained_by_contract") is True:
            gaps.add(f"{name}: check by_design_samples and explanation")
        elif stage.get("role") != "feedback" and status(stage) == "fail":
            faults.add(name)
    if not stages:
        gaps.add("missing stage contracts")
    if not cycles or count(coverage, "interrupted_cycles"):
        gaps.add("incomplete cycles")

    feedback_fail, feedback, commands = set(), set(), set()
    timing_fail, grasp = False, []
    for cycle in cycles:
        command = obj(cycle.get("command", {}))
        verdict = status(command)
        commands.add(verdict)
        tracking.add(status(command, "tracking"))
        if (cycle.get("status") == "inconclusive" or cycle.get("reference_valid") is False
                or verdict == "inconclusive" or count(command, "missing")):
            gaps.add("incomplete command or cycle")
        for name, metrics in obj(cycle.get("feedback", {})).items():
            feedback.add(name)
            verdict = status(obj(metrics))
            if verdict == "inconclusive" or count(metrics, "missing"):
                gaps.add(f"{name}: incomplete feedback")
            if verdict == "fail":
                feedback_fail.add(name)
        timings = records(cycle.get("cross_chain", []))
        for rule in records(report.get("cross_chain_rules", [])):
            if not any(t.get("name") == rule.get("name") for t in timings):
                gaps.add("missing cross-chain result")
        for timing in timings:
            verdict = status(timing)
            if verdict == "inconclusive" or not has_uncertainty(timing):
                gaps.add("missing milestones or clock uncertainty")
            timing_fail |= verdict == "fail"
        outcome = cycle.get("grasp_success")
        if outcome is not None and type(outcome) is not bool:
            raise ValueError("expected boolean or null grasp_success")
        external = cycle.get("external_outcome_evidence", report.get("external_outcome_evidence"))
        if outcome is not None and not external:
            issues.add("grasp_success lacks external outcome evidence")
            outcome = None
        grasp.append({"cycle_id": cycle.get("cycle_id"), "grasp_success": outcome})

    for finding in findings:
        code = finding.get("code")
        timing_fail |= code == TIMING
        stage = finding.get("stage")
        if code in HARD_CODES:
            hard = True
            faults.add(stage or "unknown")
            limited.discard(stage)
        if finding.get("explained_by_contract") is True:
            continue
        basis = obj(finding.get("evidence") or {}).get("association_basis")
        for interval in records(finding.get("frontier", [])):
            first = interval.get("first_failing_stage")
            if not first or first in feedback or stages.get(first, {}).get("role") == "feedback":
                continue
            if interval.get("unobserved_stages") or basis != "explicit":
                gaps.add(f"{first}: frontier needs observed stages and explicit parents")
            else:
                faults.add(first)
    if timing_fail and not any(cycle.get("cross_chain") for cycle in cycles):
        gaps.add("timing violation lacks comparable evidence")

    if gaps or issues:
        route = "evidence_insufficient"
    elif faults or ("fail" in tracking and not limited):
        route = "stage_contract_or_tracking_fault"
    elif limited:
        route = "upstream_request_or_timing"
    elif not timing_fail and feedback_fail and commands == {"pass"}:
        route = "hardware_vendor_tool"
    elif timing_fail or "fail" in commands or any(c.get("status") == "fail" for c in cycles):
        route = "evidence_insufficient"
        gaps.add("failure location unknown")
    else:
        route = None

    disposition = "quarantine"
    if hard or lost:
        disposition = "exclude"
    elif not gaps and not issues and report.get("capture_complete") is True:
        if limited:
            disposition = "relabel_or_trim"
        elif (not faults and tracking == {"pass"} and "command" in stages
              and all("by_design_samples" in s for s in stages.values())):
            disposition = "accept"
    return {
        "mode": "standalone", "triage_route": route, "capture_gaps": sorted(gaps),
        "evidence_issues": sorted(issues), "stages_to_check": sorted(faults),
        "contract_explained_stages": sorted(limited), "feedback_failures": sorted(feedback_fail),
        "cross_chain_timing_violated": timing_fail, "grasp_outcomes": grasp,
        "label_disposition": disposition, "command_tracking": sorted(tracking),
        "next_check": NEXT.get(route), "root_cause": None,
    }


def trials(value):
    runs = value if isinstance(value, list) else [value]
    if not runs:
        raise ValueError("each side needs a report")
    ids = [obj(r).get("trial_id") for r in runs]
    if any(i is not None and not isinstance(i, str) for i in ids):
        raise ValueError("invalid trial_id")
    return runs, {i.strip() for i in ids if i and i.strip()}


def coverage_profile(runs):
    evaluable = total = 0
    streams = {}
    gaps = set()
    seen = set()
    for run in runs:
        if (key := json.dumps(run, sort_keys=True)) in seen:
            continue
        seen.add(key)
        coverage, stages, cycles, _ = report_parts(run)
        targets = count(coverage, "targets")
        summary = obj(run.get("summary", {}))
        fallback = sum(status(c) != "inconclusive" for c in cycles)
        n = count(summary, "evaluable") if "evaluable" in summary else fallback
        evaluable += n
        total += max(len(cycles), n + count(summary, "inconclusive"))
        gaps.update(capture_gaps(run)[0])
        for name, stage in stages.items():
            samples, matched, possible, losses = streams.get(name, (0, 0, 0, 0))
            observed = count(stage, "samples")
            lost = sum(count(stage, key) for key in LOSS_FIELDS)
            streams[name] = (samples + observed, matched + count(stage, "matched"),
                             possible + (targets or observed), losses + lost)
    return evaluable, total, streams, gaps


def coverage_issues(left, right, strict, tier2):
    a, a_total, a_streams, a_gaps = coverage_profile(left)
    b, b_total, b_streams, b_gaps = coverage_profile(right)
    issues = sorted(b_gaps - a_gaps)
    if tier2:
        return issues
    if a_total and (not b_total or b * a_total < a * b_total or (strict and b < a)):
        issues.append(f"evaluable cycles: {a}/{a_total} to {b}/{b_total}")
    for name, (samples, matched, possible, losses) in sorted(a_streams.items()):
        after, hits, targets, lost = b_streams.get(name, (0, 0, 0, 0))
        if samples and (not after or hits * possible < matched * targets
                        or lost * samples > losses * after or (strict and after < samples)):
            issues.append(f"{name}: reduced stream coverage")
    return issues


def audit_compare(first, second, minimum, policy):
    engine = {}
    if second is None:
        engine = obj(first)
        if engine.get("schema") != COMPARE:
            raise ValueError(f"supply {COMPARE} or two report inputs")
        if type(engine.get("inconclusive")) is not bool:
            raise ValueError("expected boolean inconclusive")
        if engine.get("attribution_allowed") is True and type(engine.get("regression")) is not bool:
            raise ValueError("expected boolean regression")
        first, second = ([engine.get(side), *records(engine.get(f"additional_{side}", []))]
                         for side in ("baseline", "candidate"))
    (left, a_ids), (right, b_ids) = trials(first), trials(second)
    a, b = left[0], right[0]
    root = a.get("root_input_sha256")
    cycles = a.get("cycle_input_sha256")
    tier = engine.get("tier")
    tier2 = tier == EXPERIMENTAL
    allowed = engine.get("attribution_allowed") is True
    strict = (tier in ("strict_replay", "StrictReplay") and allowed
              and len(left) == len(right) == 1 and len(a_ids) == 1 and a_ids == b_ids
              and isinstance(root, str) and len(root) == 64
              and all(char in "0123456789abcdef" for char in root)
              and root == b.get("root_input_sha256")
              and bool(cycles) and cycles == b.get("cycle_input_sha256"))
    insufficient = not strict and min(len(a_ids), len(b_ids)) < minimum
    attributed = strict or (tier2 and allowed and not insufficient)
    issues = sorted(set(coverage_issues(left, right, strict, tier2) + engine.get("coverage_issues", [])))
    degraded = bool(issues) or engine.get("coverage_degraded") is True
    hard = records(engine.get("new_hard_violations", [])) if attributed else []
    inconclusive = not attributed or engine["inconclusive"]
    regression = (degraded or bool(hard) or engine["regression"]) if attributed else None
    gate = {"regression": inconclusive or regression is True or degraded,
            "coverage_drop": degraded, "new_hard_violation": bool(hard),
            "inconclusive": inconclusive}.get(policy, False)
    if not strict and not tier2:
        tier = "descriptive_comparison"
    return {
        "mode": "standalone", "tier": tier,
        "attribution_allowed": attributed and (tier2 or not inconclusive),
        "independent_trials": {"baseline": len(a_ids), "candidate": len(b_ids)},
        "min_trials": minimum, "insufficient_independent_trials": insufficient,
        "coverage_degraded": degraded, "coverage_issues": issues,
        "new_hard_violations": hard, "inconclusive": inconclusive, "regression": regression,
        "fail_on": policy, "gate_failed": gate,
    }


def demo():
    report = {
        "schema": REPORT, "trial_id": "demo",
        "capture_complete": None, "container_truncated": False,
        "stages": {
            "command": {"status": "pass", "contract_violations": 0},
            "limiter": {"contract_violations": 0, "by_design_samples": 2, "explained_by_contract": True},
        },
        "cross_chain": [{"status": "fail", "measured_margin_ms": -50, "uncertainty_ns": 0}],
    }
    return {
        "mode": "standalone", "report": report, "audit": audit_report(report),
        "comparison": audit_compare(report, report, 3, "regression"),
    }


def delegate(action, paths, **options):
    if any(Path(path).suffix.lower() not in RAW for path in paths):
        raise ValueError("expected diagnostic JSON, MCAP, CSV or JSONL")
    engine = None if os.getenv("PLECTRUM_DISABLE_LOCAL_BIN") == "1" else shutil.which("plectrum")
    if not engine:
        raise ValueError("no engine; supply .json diagnostic reports")
    command = [engine, "--format", "json", action, *map(os.path.abspath, paths)]
    for key, value in options.items():
        if value:
            command += ["--" + key.replace("_", "-"), value if key == "fail_on" else os.path.abspath(value)]
    try:
        return subprocess.run(command).returncode
    except OSError as error:
        print(json.dumps({"error": str(error)}))
        return 1


def arguments():
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("demo")
    sub.add_parser("audit-report").add_argument("trace")
    cmd = sub.add_parser("diagnose")
    cmd.add_argument("trace")
    cmd.add_argument("--config")
    for action in ("audit-compare", "compare"):
        cmd = sub.add_parser(action)
        cmd.add_argument("baseline")
        cmd.add_argument("candidate", nargs="?" if action == "audit-compare" else None)
        cmd.add_argument("--fail-on", choices=POLICIES)
        if action == "audit-compare":
            cmd.add_argument("--min-trials", type=int, default=3)
        else:
            cmd.set_defaults(min_trials=3)
            cmd.add_argument("--baseline-config")
            cmd.add_argument("--candidate-config")
    return parser.parse_args()


def main():
    args = arguments()
    action = args.action
    try:
        if action == "demo":
            result = demo()
        elif action in ("audit-report", "diagnose"):
            if action == "diagnose" and Path(args.trace).suffix.lower() != ".json":
                return delegate(action, [args.trace], config=args.config)
            result = audit_report(read(args.trace))
        else:
            paths = (args.baseline, args.candidate)
            if action == "compare" and any(Path(p).suffix.lower() != ".json" for p in paths):
                return delegate(action, paths, baseline_config=args.baseline_config,
                                candidate_config=args.candidate_config, fail_on=args.fail_on)
            minimum = args.min_trials
            if minimum < 2:
                raise ValueError("--min-trials must be at least 2")
            candidate = read(args.candidate) if args.candidate else None
            if paths[1] and candidate is None:
                raise ValueError("null candidate report")
            result = audit_compare(read(paths[0]), candidate, minimum, args.fail_on)
        print(json.dumps(result, sort_keys=True, allow_nan=False))
        return 3 if result.get("gate_failed") else 0
    except (OSError, ValueError, TypeError, RecursionError) as error:
        print(json.dumps({"mode": "standalone", "error": str(error)}))
        return 2


if __name__ == "__main__":
    sys.exit(main())
