# VLA teleop action-clipping and dataset label audit

A teleop writer can store the operator's or retargeter's 50 Hz `target` as `action` while a 1 kHz `safety_limiter` caps each step by `r_max` and clamps joint position to `bounds`. The resulting `command` can differ substantially from the training label. Plectrum checks the limiter's hard constraints at native cadence before evaluating how closely it follows the request.

## Capture and diagnose

Record `target`, `safety_limiter`, and `command` with the original timestamps and the upstream frame each stage consumed. Map the label writer's episode and row IDs to the native observations. Record independent feedback in the same evidence chain when the dataset uses physically executed motion. Use the deployed controller configuration and URDF for rate and position limits and the collection requirements for tracking criteria.

```sh
plectrum inspect episode.mcap
plectrum diagnose episode.mcap --format json
```

Pass `--config run.json` when the capture needs an external run configuration. Inspect `capture_complete`, `container_truncated`, `capture_health.streams[].seq_gaps`, and `coverage.streams.<stream>.seq_gaps`. Check sequence continuity and missing associations on the action chain. `capture_complete: null` means the source has no capture ledger. Verify continuity from the source records before admitting those episodes.

## Episode disposition

Use the limiter's `coverage.streams.safety_limiter` counters or the corresponding configured stream name. Check the other contract-bearing stages for violations too. Apply the first row whose evidence is satisfied.

| Disposition | Deterministic evidence | Dataset action |
|---|---|---|
| Fault / Incomplete Episode | Any `contract_violations > 0`, `capture_complete == false`, truncated container, or dropped-frame gap | Exclude the entire episode. For `contract_overspeed`, use the finding's stage and sample to inspect adjacent native outputs and the controller path even when command tracking passes. For a gap, check the produced, consumed, and persisted counts and route to capture triage. |
| By-Design Clipped Dirty-Label Episode | `by_design_samples > 0 && contract_violations == 0 && explained_by_contract == true` on the limiter with complete coverage | Keep `r_max` and position bounds intact. Replace affected `target` labels with dispatched `command` labels or feedback-confirmed execution increments. Cut sustained saturated intervals with no useful motion when they should be excluded. Preserve any separate failed tracking or task verdict. |
| Clean Episode | `by_design_samples == 0 && contract_violations == 0`, `capture_complete != false`, no gaps, and `cycles[].command.tracking == "pass"` for the episode | Keep `target` as the training label. The trace supports agreement with dispatched `command` within the configured tracking criterion. |

Quarantine episodes with inconclusive tracking or missing action-chain evidence if the available evidence cannot establish a disposition. Record what evidence is missing.

## Relabel affected samples

1. Use `findings[]` with `explained_by_contract: true` and their source rows and timestamps to review reported tracking-deviation intervals. Use recorded parent references and the dataset's sampling rule to map commands to training rows. The aggregate `by_design_samples` count covers native-rate limit samples, including clips below the reporting threshold for tracking deviations. Verify row-level coverage against the source observations before using a finding's interval to trim data.
2. For commanded-position labels, take the dispatched `command` at the recorded action boundary. For delta labels, use positions at the dataset's declared interval endpoints and compute the increment in its declared units and frame. Use feedback-confirmed increments when the dataset calls for actual motion and the feedback supports that association. Keep unclipped `target` values as separate intent if needed. Use the observed dispatch or confirmed increment as the training label in clipped intervals.
3. Preserve observation/action alignment and episode boundaries when slicing. Keep an audit record with episode and row IDs, the label source and command or feedback frame IDs, the intervals retained or removed, and the Plectrum report used for the disposition.
