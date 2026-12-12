---
name: plectrum-diagnostics
description: >-
  Diagnose robot control-chain deviations across mixed rates, clocks and stages.
  Use for probe placement, abnormal motion, cross-chain timing, VLA action clipping,
  replay regression gates or offline review of Plectrum JSON evidence. Use a local
  engine for raw traces or the bundled Python auditor for saved reports. Skip
  unrelated UI, business logic and isolated firmware maintenance.
---

# Plectrum

Identify the first supported deviation on each branch. Separate the observed fault domain, competing explanations and the smallest check that could distinguish them. Never infer a physical outcome from commanded motion.

Confirm the scope of offline inspection, replay and visualization. Attaching a recorder to a live process and commanding motion are separate operations requiring authorization. Work on supplied files. Preserve inputs, original timestamps, identities, native rates, units and frame conventions.

## Choose a mode

**Raw recording and local engine.** Use the local stdio server `plectrum mcp` with `plectrum_inspect`, `plectrum_diagnose` and `plectrum_compare`, or the matching CLI. Use the engine for matching, metrics, contracts and statistical decisions. Resampling or nearest-time joins can hide a single control tick.

1. Map the root request, software branches, actual consumption and dispatch boundaries, and independent physical feedback. Build `run.json` from the deployed model, code and task requirements. Never fit thresholds to the failing trace. Omit the config only if embedded.
2. Start at tier 0 with existing `.mcap`, supported `.csv` or `.jsonl` data and bounded matching. At tier 1 verify unique unchanged source stamps before enabling `stamp_lineage`. At tier 2 record explicit consumed parents at native cadence. See [instrumentation and contracts](references/evidence-and-contracts.md).
3. Inspect capture health first. Diagnose only evaluable intervals. Preserve the first passing and failing samples, including any unobserved stages. For visual review, open the HTML offline and load the separate overlay alongside the unmodified recording.

```sh
plectrum inspect recording.mcap --config run.json
plectrum diagnose recording.mcap --config run.json --format json --out report.json
plectrum diagnose recording.mcap --config run.json --format html --out report.html --foxglove-overlay overlay.mcap
```

**Saved evidence or no engine.** From this Skill directory use the [bundled auditor](scripts/audit_evidence.py) with Python 3.9+ and the standard library. Set `PLECTRUM_DISABLE_LOCAL_BIN=1` to force standalone operation. The demo is synthetic. If only raw traces are available without an engine, request the corresponding JSON exports and capture ledger. Leave raw metrics unresolved.

```sh
python3 scripts/audit_evidence.py demo
python3 scripts/audit_evidence.py audit-report report.json
python3 scripts/audit_evidence.py audit-compare compare.json --fail-on regression
python3 scripts/audit_evidence.py audit-compare before.json after.json --min-trials 3 --fail-on coverage_drop
```

The same script can delegate `diagnose recording.mcap --config run.json` and `compare before.mcap after.mcap --fail-on regression` to an existing local executable. JSON inputs stay local to the auditor. Report both evidence gaps and the gate result. Exit 0 means the requested operation succeeded, 3 a blocked gate, 2 invalid arguments or evidence, and 1 an engine runtime failure.

## Interpret and hand off

Follow the [triage playbooks](references/triage-playbooks.md). For VLA labels trace the writer across a low-rate upstream target (e.g. 50 Hz) and a high-rate limiter or control loop (e.g. 1 kHz). Check per-stream contract counters and every cycle's command tracking. Validate task geometry on the dispatched output after all component limits.

Use these Luthier workflows when available. With this package alone, include the listed evidence and next check in the [audit report](templates/diagnostic-audit-report.md). No additional Skill is required.

| Boundary | Handoff |
|---|---|
| Unclear execution contract or multiple domains | `robotics-engineering` with scope, stage map and missing evidence |
| Frames, transforms or fit ambiguity | `frame-and-calibration` with units, conventions and independent motions |
| Mapping changes task geometry | `motion-retargeting` with source and final-window comparisons |
| Constrained solver | `inverse-kinematics` with model, active bounds, residual and seed |
| Queues, stale sources or obsolete epochs | `realtime-control-runtime` with enqueue, consume and commit times |
| Only feedback deviates while commands and coordination pass | `actuation-fault-triage` to gather drive, supply and bus evidence before vendor diagnostics |
| Measured closed-loop dynamics | `control-response-tuning` with interface semantics and command-response traces |
| Dataset writer or row semantics | `dataset-recording-audit` with episode IDs, sampling rule and label lineage |

## Gate a change

Preserve a reproducer and a passing reference. For strict replay fix root inputs, trial, initial state, model, judge and span. Change one variant. Confirm the failing run blocks and the repaired run passes. Check coverage and hard violations even when average error improves. Preserve the exit status and JUnit output.

```sh
plectrum compare baseline.mcap candidate.mcap --baseline-config before.json --candidate-config after.json --fail-on regression --junit results.xml
plectrum compare b1.mcap c1.mcap --baseline-trial b2.mcap --baseline-trial b3.mcap --candidate-trial c2.mcap --candidate-trial c3.mcap --min-trials 3 --fail-on regression
```

The second command is for Tier-2 experimental comparisons with embedded configs. Count unique independent trial IDs on each side. Keep segments and exports of a trial together. Withhold attributed improvement when either side falls short or the result is inconclusive.
