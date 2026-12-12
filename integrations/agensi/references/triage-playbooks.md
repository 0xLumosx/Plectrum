# Triage playbooks

Start with `capture_health`, truncation, missing parents, ambiguous matches and the configured clock uncertainty. Inspect each `frontier` from the last supported pass to the first supported failure. Cite the actual frame IDs, timestamps and revision of the relevant producer or consumer. A route suggests a check. Leave `root_cause` open.

## Choose the next check

- **`evidence_insufficient`**. Reconcile Produced, Consumed and Persisted counts by stream and epoch. Locate sequence gaps even when totals agree. For incomparable clocks acquire a measured offset and uncertainty or use a shared monotonic clock. Repeat only the affected interval with the same request and explicit parents. Never claim same-source causality from time proximity.
- **`stage_contract_or_tracking_fault`**. A hard `contract_overspeed` matters even if the output lands exactly on target. Inspect adjacent native timestamps, channel order, units, clamp order, prior state and the actual consumed input. Test boundary and reset cases. For tracking-only failures check the configured criterion and stage frontier independently.
- **`upstream_request_or_timing`**. A compliant limit can delay a task. Keep safety bounds intact. Replay the same input and change only the upstream buffer delay. Compare publication, queue residence, limiter onset, output threshold and downstream trigger.
- **`hardware_vendor_tool`**. Require passing software commands, no contract or coordination failures and a feedback-only deviation. Start with `actuation-fault-triage`. Preserve SDK dispatch IDs, physical measurements, drive status, power and bus counters before the first fault. Compare these records with vendor diagnostics under the same load and time window. Avoid upstream edits.

## Cross-chain timing

For a closure-before-lift rule, measure lead as lift time minus first qualifying closure time. Compare it with the required minimum and quote the sampling intervals and clock bounds. If uncertainty spans the threshold, keep the verdict unresolved. Trace both branches to the common source. A delayed request and an unchanged limiter duration can explain a missed lead even when every individual stage passes. Preserve `cross_chain_timing_violated` separately from tracking.

Check the declared free-space or object condition. The same load and aperture could indicate a free-space stall or be consistent with contact. Keep `grasp_success` null without independent outcome evidence. Even if every joint stays in bounds, evaluate the post-limit geometry over the entire protected interval.

## VLA action labels

Identify whether the writer stores intent, dispatched positions, deltas or measured motion. Retain the low-rate target (e.g. 50 Hz), high-rate limiter and command (e.g. 1 kHz), and independent feedback at native rates. Review `coverage.streams`, `cycles[].command.tracking` and the capture ledger before interpreting `label_disposition` for upstream target labels.

| Disposition | Evidence and action |
|---|---|
| `exclude` | Any hard contract violation, confirmed drop, truncation or incomplete capture excludes the whole episode. Route overspeed to the stage owner and gaps to the capture owner. |
| `quarantine` | Hold unresolved episodes, including a missing ledger, unknown continuity or an explanation without supporting samples. Resolve missing counters and inconclusive tracking before accepting clean labels. |
| `relabel_or_trim` | With complete evidence, the limiter has `explained_by_contract == true`, `by_design_samples > 0` and `contract_violations == 0`. Preserve limits and record any separate task or tracking failure. |
| `accept` | Complete coverage, explicit zero clip and violation counters, and passing command tracking across cycles support agreement within tolerance. This establishes no physical outcome. |

## Relabel affected samples

1. Use `findings[]` with `explained_by_contract: true` and their source rows and timestamps to review reported tracking-deviation intervals. Use recorded parent references and the dataset's sampling rule to map commands to training rows. The aggregate `by_design_samples` count covers native-rate limit samples, including clips below the reporting threshold for tracking deviations. Verify row-level coverage against the source observations before using a finding's interval to trim data.
2. For commanded-position labels, take the dispatched `command` at the recorded action boundary. For delta labels, use positions at the dataset's declared interval endpoints and compute the increment in its declared units and frame. Use feedback-confirmed increments when the dataset calls for actual motion and the feedback supports that association. Keep unclipped `target` values as separate intent if needed. Use the observed dispatch or confirmed increment as the training label in clipped intervals.
3. Preserve observation/action alignment and episode boundaries when slicing. Keep an audit record with episode and row IDs, the label source and command or feedback frame IDs, the intervals retained or removed, and the Plectrum report used for the disposition.
4. Trim sustained saturation with no useful motion. Keep original episodes immutable. Split at removed intervals to avoid false adjacent actions. Hand `dataset-recording-audit` the writer revision, row-to-frame map, before/after counts, units and sampling rule. Recheck observation alignment, split boundaries and label semantics before admitting the derived dataset.
