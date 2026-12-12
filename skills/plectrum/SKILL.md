---
name: plectrum
description: >-
  Diagnose abnormal robot, dexterous-hand, teleoperation, or VLA control motion and
  cross-module latency or amplitude deviations. Use for control-chain probe instrumentation
  and replay regression checks after algorithm or parameter changes, and to audit VLA
  teleop datasets for clipped action labels. UI-only changes such as panel copy
  follow the UI workflow. Route single-motor
  registers, low-level PID tuning, and firmware updates to the vendor's own tools.
---

# Plectrum

## Hard guardrails

- Use `plectrum_inspect`, `plectrum_diagnose`, and `plectrum_compare` via local stdio `plectrum mcp`, or use the matching CLI commands. Let Plectrum compute every diagnostic metric, lineage match, contract verdict, and regression decision. Never use ad hoc Python/pandas `resample` or `merge_asof` to infer thresholds or align multi-rate streams. Preserve native timestamps and every high-frequency sample.
- Report `observed` versus `derived` values independently of `explicit` versus `inferred` association. A bounded time-window match remains inferred even when the metric is deterministic. Include coverage, clock uncertainty, and evidence gaps where they affect the result. Claim physical grasp success only with external outcome evidence.

## Execution Contract & Freshness

- When republishing cached data, retain the original source sample identity, timestamp, and `epoch`. Log publish time separately and compute age from the source timestamp in a comparable clock domain. Transport activity can continue after the source expires. Reject late results from an obsolete `epoch` before they can update current state.
- A per-joint `BY_DESIGN` limit can change relative poses, fingertip aperture, and cross-chain timing. Keep the limits intact and check the task criteria on the final dispatched output, using the declared kinematic model and time window. Use measured feedback for physical execution claims.

## Scope & Domain Handoff

- Check the authorized scope separately for offline inspection, replay, visualization, attaching a recorder to a running system, and commanding physical motion. Confirm that a replay is offline before launching it under offline scope. Live motion requires explicit authorization from the user. Documentation and command examples grant no motion authorization.
- Hand off the first deviating stage, frame IDs, interval, contract and capture health to the matching [Luthier skill](https://github.com/0xLumosx/Luthier).

| Evidence boundary | Skill |
|---|---|
| Unclear execution contract or multiple domains | `robotics-engineering` |
| Frames, transforms or calibration | `frame-and-calibration` |
| Motion mapping changes task geometry | `motion-retargeting` |
| Constrained solver or IK | `inverse-kinematics` |
| Queues, stale sources or obsolete epochs | `realtime-control-runtime` |
| Commands and coordination pass, with a physical feedback deviation | `actuation-fault-triage` |
| Measured closed-loop dynamics or gains | `control-response-tuning` |
| Dataset writer, sampling or label semantics | `dataset-recording-audit` |

## Workflow 1 · Auto-Onboard & Instrument

1. Scan the robot repository for recordings, message definitions, control loops, and the path to the vendor SDK. Map the root input, software stages, upstream dependencies, command boundary, and independent physical feedback. Record each stream's payload, unit, frame, clock domain, and native cadence.
2. Generate `run.json` from that map. Scan `*.urdf` for the robot model, controlled joint order, and tip links. Trace controller rate and position clamps to their source and unit. Populate `urdf_xml`, `use_urdf_limits`, stage contracts, and `cross_chain_rules` from the model, implementation, and task requirements. Keep tolerances and deadlines traceable to requirements or configuration. Surface missing values without fitting a contract to the trace under test. See the [configuration and probe reference](references/instrumentation-and-contracts.md).
3. Start at **tier 0** with existing `.mcap` (including supported rosbag2 data) or a supported CSV/JSONL table. Run `plectrum inspect recording.mcap --config run.json` before diagnosis. Use declared bounded windows for inferred lineage and retain any ambiguous intervals as evidence gaps.
4. Move to **tier 1** when messages already preserve the consumed source's timestamp. Verify assignment or forwarding in the publishers/subscribers, then enable `stamp_lineage: true` on the relevant streams. Check repeated stamps, restarts, and clock resets. Use inferred evidence where a stamp does not uniquely identify the parent.
5. Move to **tier 2** when handoff identity, fan-in, or native-rate transients need explicit capture. Locate the C/C++/Rust loop and the actual read/write boundaries. Insert the `plectrum_probe.h` or `plectrum-probe` producer there and carry the consumed frame's context across stages. For C/C++, use `plectrum_ctx_t`. Build and capture at native rates, then rerun inspect to check the Produced / Consumed / Persisted ledger and the recorded parent references.

## Workflow 2 · Triage & Source Localization

1. Run `plectrum diagnose recording.mcap --config run.json --format json`. Check evaluability first. Resolve missing intervals, missing parents, or incomparable clocks before assigning timing or module responsibility.
2. Route by evidence in this order:
   - **Command fully passes, zero contract and cross-chain violations, only physical feedback deviates.** Start with `actuation-fault-triage`. Freeze power and bus telemetry and latched fault evidence before handing off to the hand/arm vendor's official diagnostic tool. Include the command and feedback frame IDs, time interval, units, offsets and capture health. Verify the specific hardware cause there.
   - **Stage lags its request, `explained_by_contract == true` with positive `by_design_samples` and zero contract violations.** Keep the safety limiter intact. Check upstream for an infeasible step or a late request. Keep any task timing failure visible. For dataset labels, use Workflow 4.
   - **A nonempty `frontier`, `cross_chain_timing_violated`, or `contract_overspeed`.** Start with the earliest supported interval on every implicated branch. For timing, inspect both milestone chains and compare the onset at each handoff. For overspeed, inspect the reported stage even if its output closely tracks the request. Inspect the producer/consumer, queue, clamp, and timestamp code using `rg`, `git diff -- <path>`, and `git log -p -- <path>`. Cite the relevant `path:line` and commit. Propose the smallest replay or added probe that distinguishes two competing hypotheses.
3. Use the [symptom matrix](references/cross-module-triage-matrix.md) for targeted checks and the [report template](templates/triage-and-regression-report.md) for handoff.
4. For visual review, run `plectrum diagnose recording.mcap --config run.json --format html --out report.html --foxglove-overlay overlay.mcap`. Open the self-contained HTML offline. Load the companion MCAP with the original recording in Foxglove to see derived timeline markers. The CLI writes the overlay to a separate file.

## Workflow 3 · Lock-in Regression

1. Preserve the failing recording and its config. Replay the same root input against a passing reference and the candidate with the same model, initial conditions, judge configuration, and capture span. Use the failing recording to verify detection and the passing recording to gate future changes.
2. Run the comparison below. If the captures embed their full configs, the two config options may be omitted.
   ```sh
   plectrum compare baseline.mcap candidate.mcap \
     --baseline-config baseline_run.json --candidate-config candidate_run.json \
     --fail-on regression --junit ci-plectrum.xml
   ```
3. Require `StrictReplay` for controlled regression claims. Check new findings, verdict transitions, and coverage separately from mean error. Confirm the historical failure trips the gate and the repaired replay passes.
4. Add the command to the repository's test script or CI and publish the JUnit artifact. Preserve the exit status through wrappers. Use `0` for gate pass, `3` for regression blocked, `2` for argument error, and `1` for runtime error.
5. For compatible hardware trials, use Tier 2:
   ```sh
   plectrum compare b1.mcap c1.mcap \
     --baseline-trial b2.mcap --baseline-trial b3.mcap \
     --candidate-trial c2.mcap --candidate-trial c3.mcap --min-trials 3 \
     --fail-on regression
   ```
   Each side can also take a JSON manifest such as `{"trials":[{"trace":"b1.mcap"},{"trace":"b2.mcap"},{"trace":"b3.mcap"}]}`. Give each independent trial its own `trial_id` and retain the ID on every segment or export of that trial. Base inference on independent clusters and check coverage separately. When either side falls below the minimum or the report is inconclusive, withhold a statistical regression claim.

## Workflow 4 · VLA Teleop Action-Clipping & Dataset Label Audit

1. Identify the stream that supplies the dataset's `action` column. Capture the 50 Hz `target`, the 1 kHz `safety_limiter` and dispatched `command`, and any independent feedback at their native rates. Preserve the recorded lineage from target to command and the dataset's row IDs. Run `plectrum inspect`, then `plectrum diagnose episode.mcap --format json` with the recorded stage contract and tracking criteria.
2. Apply these dispositions in order. Use `coverage.streams` for per-stage counters, the capture ledger for gaps, and `cycles[].command.tracking` for command tracking.
   - **Fault / Incomplete Episode.** Any `contract_violations > 0`, `capture_complete == false`, or dropped-frame gap excludes the entire episode from training. Route hard violations such as `contract_overspeed` to controller triage even if tracking passes. Route capture gaps to the producer or recorder.
   - **By-Design Clipped Dirty-Label Episode.** On the limiter, `by_design_samples > 0 && contract_violations == 0 && explained_by_contract == true` identifies legal clipping. Keep the safety limits intact. Replace upstream `target` labels in affected intervals with the dispatched `command` or feedback-confirmed execution increments. When saturation persists without useful motion, slice out those intervals. Preserve any task or tracking failure in the audit record.
   - **Clean Episode.** With `by_design_samples == 0 && contract_violations == 0`, `capture_complete != false`, continuous coverage, and passing tracking, the recorded `target` agrees with `command` within the configured tracking criterion. Accept the labels for training. Use independent feedback for claims about physical execution.
3. Hold any episode whose evidence cannot establish one of these outcomes. Follow the [VLA audit reference](references/vla-action-clipping-audit.md) for field paths, relabeling and trimming.
