# VLA teleop action-clipping audit

These synthetic captures represent the native-rate chain `target` (50 Hz) → `safety_limiter` (1 kHz) → `command` (1 kHz). Each records one rotary gripper channel in radians and embeds the run configuration, URDF, clock, and finalized capture-health ledger. Parent IDs carry the exact handoff at each publication. The captures measure command tracking and include no physical feedback.

The URDF supplies `r_max = 2 rad/s` and joint bounds `[0, 0.6] rad`. The limiter can move `0.002 rad` per 1 ms tick with a configured contract tolerance of `0.0001 rad`. Command tracking allows `0.01 rad` of error.

| Capture | Injection | Limiter outcome | Command tracking / cycle |
|---|---|---|---|
| `clean_episode.mcap` | The target rises `0.001 rad` every 20 ms, within the per-tick budget. | 0 by design, 0 violations | pass / pass |
| `clipped_dirty_label_episode.mcap` | At 40 ms the target steps to `0.16 rad`. Command ramps by `0.002 rad` per tick, reaching the target at 119 ms. | 79 by design, 0 violations, deviation explained by contract | fail / fail |
| `fault_overspeed_episode.mcap` | At 40 ms the limiter jumps `0.16 rad` in one 1 ms tick and the command follows. | 1 `contract_overspeed`, deviation unexplained by contract | pass / fail |

The clipped capture fails tracking with a peak error of `0.158 rad` while the limiter complies with the contract. The overspeed capture has zero tracking error while its limiter violates the hard rate limit. [Expected assertions](expected_assertions.json) record both outcomes for regression tests.

From this directory, regenerate with Python 3's standard library and verify the resulting bytes with `--check`.

```sh
python3 generate_fixture.py
python3 generate_fixture.py --check
plectrum diagnose clean_episode.mcap --format json
plectrum diagnose clipped_dirty_label_episode.mcap --format json
plectrum diagnose fault_overspeed_episode.mcap --format json
```
