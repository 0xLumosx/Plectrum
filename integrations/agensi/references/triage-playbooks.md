# Triage playbooks

| Route | Evidence to cite | Smallest discriminating check |
|---|---|---|
| `hardware_vendor_tool` | Software command passes, contracts and cross-chain rules have no violations, and only physical feedback deviates. | Replay the same command. Compare the recorded SDK command and vendor-tool feedback in the same operating interval. Include frame IDs, units and clock uncertainty in the handoff. |
| `upstream_request_or_timing` | Stage lag is explained by a compliant limit, or a cross-chain rule fails while the downstream limiter remains compliant. | Preserve the safety limit. Replay the same request and measure the onset at policy publication, limiter input and output, and the downstream trigger. Change one upstream buffer or request parameter at a time. |
| `stage_contract_or_tracking_fault` | A hard stage-contract violation or a supported first failing stage outside contract-explained behavior. | Record the last passing input and first failing output at native cadence with parent IDs. Check the active bounds, rate limit and actual sample interval at the stage boundary. |
| `evidence_insufficient` | Missing milestones, incompatible clocks, inferred lineage where an explicit parent is needed, or loss between production and persistence. | Repeat only the affected interval with a common monotonic clock or measured offset bound, explicit parent IDs and a finalized ledger. Hold the request and configuration fixed. |

## Arm and hand timing

Check hand closure and arm lift as separate milestones. A compliant hand limiter can still finish after the arm trigger if the policy delivers the request late. Use the configured lead, timestamp uncertainty and measured request and output boundaries to narrow the next experiment. Keep physical outcomes separate from software timing.

## VLA action labels

Trace the dataset action label to its source stage. If intent, limited command and feedback differ, preserve these as separate fields in the evidence. Verify the writer's semantics before identifying a training label as clean or affected. Capture all three signals on the same replay window to determine whether clipping starts before or after the label is recorded.
