---
name: plectrum-diagnostics
description: >-
  Audit robotic control-chain diagnostic reports, distinguish upstream timing from
  stage-contract and physical feedback deviations, and check replay or trial
  evidence for regressions. Runs with Python 3.11 or later.
---

# Plectrum Diagnostics

1. Ask for the report, comparison, or recording the user wants to inspect. Work with the explicitly supplied files and preserve the native timestamps, units and stage names.
2. Start with `python3 scripts/audit_evidence.py demo` to see a synthetic timing failure and a blocked comparison. For a diagnosis, run `python3 scripts/audit_evidence.py audit-report report.json`. Follow the returned `triage_route` and `next_check`, and cite evidence from the source report.
3. Audit a saved comparison with `python3 scripts/audit_evidence.py audit-compare compare.json --fail-on regression`. For reports or arrays of trial reports, pass both files and use `--min-trials 3` or the minimum the experiment calls for. Review coverage separately from performance and preserve the gate exit status.
4. For explicitly supplied MCAP, CSV or JSONL traces, `diagnose trace.mcap --config run.json` and `compare baseline.mcap candidate.mcap --fail-on regression` use a Plectrum engine already present on the local command path. Omit the config for recordings with embedded configuration. Both commands also accept diagnostic JSON and select standalone auditing automatically.

The standalone audit needs only Python's standard library. Set `PLECTRUM_DISABLE_LOCAL_BIN=1` to force this mode. Use the [evidence contract](references/evidence-and-contracts.md), [triage playbooks](references/triage-playbooks.md), and [report template](templates/diagnostic-audit-report.md) to interpret results and document the follow-up.
