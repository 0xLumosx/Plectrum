# Evidence and contracts

## Three ways to capture

1. **Tier 0, existing traces.** Inspect the recording and map each stream's payload, frame, unit, clock and rate. Retain all native samples. Declare bounded lag, matching window and lateness from the implementation. Mark ambiguous and missing observations. Window matches remain inferred.
2. **Tier 1, propagated stamps.** Trace each assignment across publishers and subscribers. Use `stamp_lineage: true` only when a source stamp identifies one consumed sample. Check duplicates, resets and epoch changes. Log publish time separately. Compute age from the original source time and reject obsolete epoch results before commit.
3. **Tier 2, explicit probes.** For authorized capture start `plectrum record --shm /plectrum_trace --out raw.mcap` with a unique session and new file. Wait for readiness. Register streams with `plectrum_probe.h` or `plectrum-probe` outside the loop. Claim one producer lane per thread. Pass the actual consumed context (`plectrum_ctx_t` in C or C++) alongside each value, including across threads. Emit at read and dispatch using native monotonic timestamps. Retain the attempted identity on ring overflow, never block or retry in the loop. Expose fan-in overflow. Stop producers before draining and finalizing the recorder. Inspect again.

## Configure from the deployed chain

Use native `Run` for branched and mixed-rate recordings. Give the CLI `--config run.json` unless the recording embeds the full run. Keep stream names, IDs, payload types, units, frames and clock domains consistent with the capture metadata. Generate the config from the repository's actual controller topology.

| JSON field | Shape and use |
|---|---|
| `run_id`, `trial_id`, `task` | Nonempty run and independent trial identifiers; `task` is `"tracking"` or `"pinch"`. |
| `streams[*]` | `stream_id`, `name`, `role` (`"stage"` or `"feedback"`), `payload_kind` (`"scalar_f64"`, `"tips_xyz_mm"`, `"f64_vector"` or `"joint_state_f64"`), `unit`, `frame`, `clock_domain_id` and `clock_domain`. Use `target` for the input root and `command` for the primary command. |
| `streams[*].upstream` | Array of direct parent stream IDs for software stages. Empty on the root and on independent feedback. Record per-observation parents from the samples actually consumed. |
| `streams[*].window` | `lag_ns`, `epsilon_minus_ns`, `epsilon_plus_ns`, `lateness_ns`. Use an evidence-backed lag/window and a declared out-of-order budget. |
| `streams[*].stamp_lineage` | Boolean opt-in for an unchanged, uniquely attributable propagated source stamp. Explicit parent IDs take precedence. |
| `streams[*].joint_names` | Ordered actuated joint names matching the payload's position channels. Map to the URDF source joint and let the model evaluate the corresponding `mimic` joint. |
| `streams[*].contract` | `r_max` is a vector of native units per second, `bounds` is a vector of `[lower, upper]` pairs in channel order, `tol` is a scalar in native units, and `max_lag_ns` is an optional nanosecond lag bound or `null`. Source these values from the controller or model and its specifications. |
| `clocks[*]` | `clock_domain_id`, `clock_domain`, `ref_domain`, `offset_ns`, `uncertainty_ns`, `t_sample_ns`. Document clock comparability independently of lineage. |
| `criteria` | `tracking_max_mm` (alias `tracking_max`; native units for tracking), `closed_max_mm`, `released_min_mm`, `hold_range_max_mm`, `hysteresis_mm`, `min_duration_ns`, `phase_min_duration_ns`, `max_uncertainty_ns`. Declare pinch thresholds for `"pinch"` and source task thresholds independently of the trace under evaluation. |
| `provenance`, `sample_period_ms` | Record source, initial-state, model and fixed-config identities in provenance. Use `variant` for the controlled version/parameter change. The optional `sample_period_ms` describes the reference cadence. |
| `urdf_xml`, `tip_links`, `use_urdf_limits` | Inline the XML text; the optional two-link array names the tips for a joint-state-derived distance in mm. Set the boolean to import applicable default joint bounds and velocity limits. Record the model and resolved limits as evidence. |
| `cross_chain_rules[*]` | `name`; `first_stream`, `first_channel`, `first_threshold`, `first_dir`; `second_stream`, `second_channel`, `second_threshold`, `second_dir`; and `min_margin_ns`. Streams are names, channels are zero-based, and each threshold uses its own channel's units. Example directions `"at_least"` for joint closure and lift, or `"at_most"` for a closing gap. The first milestone plus the required lead must precede or equal the second. |
| `contact_mode` | Explicitly use `"free"` or `{"object":{"width_mm":[7.0,9.0],"min_load_delta":0.2,"stall_vel_eps":0.01}}`. Use the actual scenario and known width range. A contact-consistent observation leaves `grasp_success` unknown pending external outcome evidence. |

Read hard velocity and position checks before tracking and contract explanations. A hard jump that lands on the requested value is still a violation. When `by_design_samples` is positive and `explained_by_contract` is true, inspect the report for any independent hard or cross-chain violations before making a stage-wide statement. For milestone timing, cite both first qualifying samples and the sampling/clock uncertainty.

For example, a two-channel stage contract might read
`{"r_max":[1.0,1.5],"bounds":[[-1,1],[0,2]],"tol":0.001,"max_lag_ns":4000000}`.
Replace all four parameters from controller evidence. Check adjacent output differences against actual elapsed time, including the first sample after a reset. Compare the final task metric using the declared model.

## Audit exported evidence

`audit-report` accepts one `plectrum.report.v1` JSON object. It reads `coverage.streams`, `cycles` and `findings`. Compatible phase or stage metrics may supply a `stages` object keyed by stream name instead. Give `stages.command` a verdict, mark physical stages with `role: "feedback"`, and include `contract_violations` for every stage. Use `pass`, `fail` or `inconclusive` for verdicts. Include `explained_by_contract` for contract-compliant lag and any declared `cross_chain` results with their clock bounds.

Use `container_truncated: false` for complete input and `capture_complete: null` for a report generated from a table with no capture ledger. For native captures supply `capture_health` with finalization, unattributed drops, rejected frames, and the Produced, Consumed and Persisted counts by stream and epoch. Sequence gaps can remain relevant even when aggregate counts agree. Coverage reports retain missing, ambiguous, late and evicted samples.

The audit returns the proposed triage route, evidence and capture issues, and a follow-up check. A fully evaluated report without an actionable deviation can have a null route. Cite the original source intervals instead of inferring them from the audit alone.

## Evidence labels

- `value_origin` describes the value. `observed` is a direct reading and `derived` comes from a declared calculation or model.
- `association_basis` describes the linkage. `explicit` requires traceable parent identities. `inferred` allows a bounded association with disclosed matching rules, including a time window. `single_stream` describes a check within one stream. `unavailable` means the association could not be established.
- A time-window association supports a conditional observation. Keep causal claims tied to explicit parent identity and limit the conclusion to the scope of those observations. Quote a millisecond margin or latency only with its clock bound and sampling interval.
- Leave `grasp_success` null unless independent object-outcome evidence is recorded. Compatible reports may supply a cycle-level or report-level `external_outcome_evidence` reference. Closure, aperture, and contact plausibility alone establish only what was measured.

## A/B gates

A `plectrum.compare.v1` input includes baseline and candidate run reports. Strict replay audit requires the engine's verdict, matching root and cycle input digests, and a shared trial identity. For `experimental_trial_comparison`, the audit counts unique nonempty `trial_id` values across all runs on each side. It carries forward the engine's cluster-weighted comparison when both sides meet `--min-trials` and the engine allows attribution. Repeated cycles and exports do not increase the count. Two independently exported reports or arrays provide descriptive coverage checks and leave attributed regression unknown.

Coverage checks compare evaluable fractions, stream sampling and losses, and capture gaps. `coverage_drop` can trip independently of a regression claim. `new_hard_violation` uses new violations from an accepted strict replay. `regression` also blocks inconclusive input. Exit codes are `0` for success, `3` for a blocked gate and `2` for invalid arguments or input. Local engine mode preserves engine output and exit status, including `1` for runtime errors.

A saved comparison must carry a boolean `inconclusive` and, when attribution is allowed, a boolean `regression`. A missing or mistyped verdict invalidates the export. Preserve engine cluster-weighted coverage for experimental trials. Never promote a raw pair of report arrays to strict replay or compute an interval from individual cycles.
