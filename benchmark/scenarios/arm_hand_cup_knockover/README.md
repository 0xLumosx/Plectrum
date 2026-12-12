# Arm–hand cup knockover

A hand must close on a cup before the arm starts lifting. The suspect build changes only hand-policy buffering. The hand team sees a correct final target, the safety team sees a compliant limiter, and the arm team sees the original lift schedule. The vendor may see nominal device tracking while the cup tips. The ordering between the two software commands explains the coordination failure.

This is an original deterministic software replay. It contains no real robot logs, physical feedback, cup dynamics, or grasp outcome labels. The replay tests the ordering required to avoid the incident.

```text
target [50 Hz]
├─ hand_policy [200 Hz] → hand_limiter [1 kHz] → command [1 kHz]
└─ arm_planner [200 Hz] → arm_command [1 kHz]
```

The hand rotates from 0 to 0.4 rad at 2 rad/s. The URDF models the right finger as a mimic of the left. The arm rotates around its lift joint and crosses 0.05 rad at 250 ms. Both milestone channels use radians. The rule requires the hand's first sample at or above 0.4 rad to precede the arm's first sample at or above 0.05 rad by at least 10 ms.

| Run | First policy request | First closure sample | First lift sample | Lead (lift − closure) | Timing verdict |
|---|---:|---:|---:|---:|---|
| `v1_baseline` | 30 ms | 230 ms | 250 ms | +20 ms | pass |
| `v2_candidate` | 100 ms | 300 ms | 250 ms | −50 ms | fail |

The root request steps at 20 ms in both runs. The hand limiter's first positive step is one tick after the policy publication. Its 200 ms ramp and the entire arm branch remain identical relative to their own starts. The tracking tolerance spans the hand's full 0.4 rad excursion to isolate timing from tracking error. Both captures use the same model, clock, criteria, topology and lossless root samples. Per-frame parent references preserve the native rates and actual handoffs.

## Reproduce and run

Run from this directory. The script uses Python 3's standard library. It writes both run JSON files and both native MCAP observations. Each MCAP also embeds its matching run configuration.

```sh
python3 generate_fixture.py
python3 generate_fixture.py --check
```

With the M3 engine and CLI built, run:

```sh
plectrum diagnose baseline.mcap --config baseline_run.json
plectrum diagnose candidate.mcap --config candidate_run.json
plectrum compare baseline.mcap candidate.mcap \
  --baseline-config baseline_run.json --candidate-config candidate_run.json \
  --fail-on regression --junit ci-plectrum.xml
```

Compare exits `3` with a strict replay `pass → fail` transition. [Expected assertions](expected_assertions.json) give the independent injection truth and required report outcomes. The candidate must emit `cross_chain_timing_violated`. The hand limiter must explain legal rate limiting in both runs with zero contract violations. The report may name the hand and arm streams as timing endpoints. Assigning the fault to the limiter, arm planner, or hardware fails the scenario.
