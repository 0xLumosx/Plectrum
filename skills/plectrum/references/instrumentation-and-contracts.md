# Instrumentation and run configuration

## Capture at the control boundary

Register streams before real-time work. Start the recorder first and wait for its `ready` line. Choose a unique POSIX SHM session name and a fresh output path.

```sh
plectrum record --shm /plectrum_hand --out raw.mcap
```

This C++17 fragment shows two same-thread stages using `<plectrum/plectrum_probe.h>`. Keep the probe state thread-owned. Call `start` on the producer before entering its real-time loop and `stop` after emission ends, including after partial setup. Adapt the scalar payloads to the actual typed streams and use the controller's existing nonnegative monotonic timestamps at the two boundaries.

```cpp
#include <plectrum/plectrum_probe.h>

struct Trace {
    plectrum_probe_t probe{};
    plectrum_lane_t lane{};
    plectrum_stream_t policy{};
    plectrum_stream_t limiter{};
};

int start(Trace& trace, const char* shm_name) {
    trace.probe = plectrum_probe_attach(shm_name);
    const plectrum_stream_reg_t policy{
        1, PLECTRUM_STAGE, PLECTRUM_SCALAR_F64, sizeof(double), 0,
        "hand_policy", "rad", "hand_base", "host_monotonic"
    };
    const plectrum_stream_reg_t limiter{
        2, PLECTRUM_STAGE, PLECTRUM_SCALAR_F64, sizeof(double), 0,
        "hand_limiter", "rad", "hand_base", "host_monotonic"
    };
    int rc = plectrum_probe_register(&trace.probe, &policy);
    if (rc != PLECTRUM_OK) return rc;
    rc = plectrum_probe_register(&trace.probe, &limiter);
    if (rc != PLECTRUM_OK) return rc;
    rc = plectrum_probe_find(&trace.probe, policy.name, &trace.policy);
    if (rc != PLECTRUM_OK) return rc;
    rc = plectrum_probe_find(&trace.probe, limiter.name, &trace.limiter);
    if (rc != PLECTRUM_OK) return rc;
    return plectrum_probe_claim(&trace.probe, &trace.lane);
}

// The receiving loop stores this with the policy value it actually consumes.
struct PolicySample {
    double q;
    plectrum_ctx_t ctx{};
    bool attempted = false;
};

void trace_policy(Trace& trace, PolicySample& sample, int64_t t_source_ns) {
    const int rc = plectrum_probe_emit(
        &trace.lane, &trace.policy, t_source_ns, &sample.q, sizeof(sample.q),
        nullptr, 0, 0, &sample.ctx);
    sample.attempted = rc == PLECTRUM_OK || rc == PLECTRUM_ERR_RING_FULL;
}

void trace_limiter(Trace& trace, const PolicySample& consumed,
                   double limited_q, int64_t t_source_ns) {
    plectrum_probe_emit(
        &trace.lane, &trace.limiter, t_source_ns, &limited_q, sizeof(limited_q),
        consumed.attempted ? &consumed.ctx : nullptr, consumed.attempted ? 1 : 0,
        0, nullptr);
}

void stop(Trace& trace) {
    plectrum_probe_release(&trace.lane);
    plectrum_probe_detach(&trace.probe);
}
```

- Claim one SPSC lane per producer thread. Assign each `(stream_id, epoch)` cursor to one producer; bump the epoch on source restart within a capture. Across threads, pass `plectrum_ctx_t` with the consumed message using the application's existing handoff.
- Keep registration, lane claim, cleanup, retries, and logging outside the hot loop. A negative timestamp invokes the header's clock fallback. Reuse a timestamp already computed by the controller to keep the trace path free of clock calls. One emit can reference up to four parents; extra parents set `PLECTRUM_FLAG_PARENT_OVERFLOW`.
- `PLECTRUM_OK` (`0`) means success. `PLECTRUM_DISABLED` (`1`) means tracing is inactive. `PLECTRUM_ERR_INVALID` (`-1`), `PLECTRUM_ERR_BUSY` (`-2`), and `PLECTRUM_ERR_NOT_FOUND` (`-4`) indicate invalid arguments/config, registration or lane contention, and a missing registration on lookup, respectively. `PLECTRUM_ERR_RING_FULL` (`-3`) drops the new frame and returns its attempted identity. Keep that identity when the application forwards the value so downstream evidence exposes the gap. Do not retry or block the control loop.
- Release producer lanes and stop emitting before sending SIGINT or SIGTERM to the recorder to drain and finalize MCAP. Run `plectrum inspect raw.mcap --config run.json` and verify capture coverage and sequence gaps.

## `run.json` field reference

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
