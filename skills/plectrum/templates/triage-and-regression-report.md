# Plectrum triage and regression report

## Triage

- Run/build and replay input: <IDs, recording and config paths>
- Verdict: <pass / fail / inconclusive> · <upstream software / execution-side handoff / evidence gap>
- First supported deviation or timing failure: <stage(s), stream, interval, effect>

## Evidence and contracts

| Finding and source frame | Time, value, unit and limit | Value origin / association | Contract or timing result |
|---|---|---|---|
| <code; stream, epoch, seq or message/row> | <clock domain and uncertainty, measured difference, threshold> | <observed / derived; explicit / inferred / single_stream / unavailable> | <status, explanations and violation count> |

- Coverage and missing evidence: <affected streams/intervals, capture health, inference windows>
- Physical outcome evidence: <external result or unknown>

## Source and next check

- <`path:line` at commit> · <what this code does and how it relates to the finding>
- <hypothesis A vs B> · <minimal experiment, controlled input, and which observation distinguishes them>
- Execution-side handoff, when applicable: <SDK command vs feedback interval, vendor diagnostic to capture>

## Regression gate

- <replay tier, baseline → candidate verdict, coverage change and JUnit artifact>

```sh
plectrum compare baseline.mcap candidate.mcap \
  --baseline-config baseline_run.json --candidate-config candidate_run.json \
  --fail-on regression --junit ci-plectrum.xml
```
