# Evidence and contracts

## Input and output

`audit-report` accepts one `plectrum.report.v1` JSON object. It reads `coverage.streams`, `cycles` and `findings`. Compatible phase or stage metrics may supply a `stages` object keyed by stream name instead. Give `stages.command` a verdict, mark physical stages with `role: "feedback"`, and include `contract_violations` for every stage. Use `pass`, `fail` or `inconclusive` for verdicts. Include `explained_by_contract` for contract-compliant lag and any declared `cross_chain` results with their clock bounds.

Use `container_truncated: false` for complete input and `capture_complete: null` for a report generated from a table with no capture ledger. For native captures supply `capture_health` with finalization, unattributed drops, rejected frames, and the Produced, Consumed and Persisted counts by stream and epoch. Sequence gaps can remain relevant even when aggregate counts agree. Coverage reports retain missing, ambiguous, late and evicted samples.

The audit returns the proposed triage route, evidence and capture issues, and a follow-up check. A fully evaluated report without an actionable deviation can have a null route. Cite the original source intervals instead of inferring them from the audit alone.

## Evidence labels

- `value_origin` describes the value. `observed` is a direct reading and `derived` comes from a declared calculation or model.
- `association_basis` describes the linkage. `explicit` requires traceable parent identities. `inferred` allows a bounded association with disclosed matching rules, including a time window. `single_stream` describes a check within one stream. `unavailable` means the association could not be established.
- A time-window association supports a conditional observation. Keep causal claims tied to explicit parent identity and limit the conclusion to the scope of those observations. Quote a millisecond margin or latency only with its clock bound and sampling interval.
- Leave `grasp_success` null unless independent object-outcome evidence is recorded. Compatible reports may supply a cycle-level or report-level `external_outcome_evidence` reference. Closure, aperture, and contact plausibility alone establish only what was measured.

## A/B gates

A `plectrum.compare.v1` input includes baseline and candidate run reports. Strict replay audit requires the engine's strict replay verdict plus matching root and cycle input digests and a shared trial identity. For two independently exported reports, or arrays of reports, the script provides descriptive comparisons and counts unique nonempty `trial_id` values per side. Repeated cycles and repeated exports do not increase this count. A descriptive result leaves attributed regression unknown even when the sample count meets the minimum. A statistical claim needs a separate trial-level analysis.

Coverage checks compare evaluable fractions, stream sampling and losses, and capture gaps. `coverage_drop` can trip independently of a regression claim. `new_hard_violation` uses new violations from an accepted strict replay. `regression` also blocks inconclusive input. Exit codes are `0` for success, `3` for a blocked gate and `2` for invalid arguments or input. Local engine mode preserves engine output and exit status, including `1` for runtime errors.
