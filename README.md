# Plectrum

**English** | [简体中文](README.zh-CN.md)

**Distributed Control-Pipeline Tracing & Action Regression Gate for Multi-Rate Robotic Systems**  
*`OpenTelemetry` + `pytest` for robotic control pipelines — deterministic Rust core, `18 ns` C/C++/Rust real-time probes, native MCAP capture, and Agentic Workflow Skill + MCP.*

---

## Why Plectrum?

In teleoperation, dexterous manipulation, and VLA (Vision-Language-Action) control stacks, **ad-hoc Python scripts / Foxglove** handle one-off plotting, while **vendor hardware GUIs** handle motor registers, PID loops, and firmware fault codes.

Plectrum owns the **multi-module integration blind spot** sitting upstream of the vendor SDK:

```text
Operator / VLA ──► Retargeting ──► Arm & Hand IK ──► Smoothing / Safety Limiter ──► [ Vendor SDK ] ──► Actuators
└─────────────────────── Plectrum traces & gates this multi-rate DAG ───────────────────────┘   └─ Vendor GUI ─┘
```

1. **5-Minute Cross-Module Blame Triage (First-Time Value)**  
   When a grasp or coordinated motion fails—yet the hardware vendor GUI proves actuators tracked SDK commands within 2 ms with zero faults—every upstream team's isolated plots can look "normal":
   - Naive `pandas.merge_asof` or downsampled scripts erase `1 ms` transient releases at `1 kHz` and mispair multi-rate messages under jitter.
   - Naive tracking-error scripts blame safety rate limiters that are actually operating **by design**.
   - Plectrum pinpoints **the earliest diverging stage frontier on the DAG**, separates **`by_design` rate-limiting / saturation** from true **contract violations**, and catches **cross-chain timing drift** (e.g., hand closing 50 ms after the arm begins lifting).
2. **Durable Action Regression Gate (Ongoing Value)**  
   Turn field incidents into deterministic CI gates (`plectrum compare baseline.mcap candidate.mcap --fail-on regression --junit report.xml`). Plectrum verifies lossless IEEE-754 root-input equivalence before attributing regressions, audits capture coverage degradation independently, and blocks silent control regressions across refactors, solver swaps, and SDK upgrades.

### Product Boundary

| Plectrum IS | Plectrum IS NOT |
|---|---|
| Cross-stage **causal lineage tracing** + `18 ns` real-time-safe probes (`PLCTRM01` SHM → MCAP) | A 3D visualizer or log browser (use Foxglove or Rerun; Plectrum emits machine-checkable verdicts and timeline overlays) |
| Deterministic **DAG blame & contract engine** (earliest diverging frontier, `by_design` vs. `violation`, cross-chain timing) | A motor tuning GUI, CAN/EtherCAT debugger, or replacement for vendor hardware SDKs |
| Stateless **replay & CI regression gate** (`--fail-on`, JUnit XML) + **Agentic Skill & local `stdio` MCP server** | An LLM root-cause guesser (all numerical verdicts run in deterministic Rust; agents orchestrate setup, code lookup, and CI lock-in) |

---

## Core Architecture (Engine + Skill Dual-Core)

- **Deterministic Rust Core (`plectrum-core`, `plectrum-kinematics`, `plectrum-compare`)**
  - **Dual-Path Streaming Evaluation**: Path A audits every native-rate sample (catching single-millisecond glitches and hold bounce without downsampling); Path B evaluates cross-stage causal lineage across branching/merging DAGs within bounded 3-cap watermarks (`2 s / 8192 frames / 8 MiB` per stream).
  - **2-Axis Evidence & Honest Degradation**: Every metric carries `(value_origin: observed | derived) × (association_basis: explicit | inferred | single_stream | unavailable)` with weakest-link propagation. Missing intermediate stages degrade cleanly to `(last_ok, first_bad]` intervals; unsynchronized clocks never fabricate millisecond latency claims.
  - **Pure-Rust Tree URDF Forward Kinematics**: Built-in support for `fixed`, `revolute`, `continuous`, and `prismatic` joints, cascaded `<mimic>` couplings, automatic `<limit>` stage-contract import, and explicit `free` vs. `object` contact modes (kinematics alone never claims physical grasp success).
  - **4-Parameter Single-Step Re-Anchored Stage Contracts**: Evaluates `r_max`, `bounds [lo, hi]`, `tol`, and `L_max` anchored to actual `y_{k-1}` without internal simulator drift, plus `cross_chain_rules` for multi-limb coordination milestones.
- **`18 ns` Zero-Dependency Real-Time Probes & Crash-Isolated Sidecar (`plectrum_probe.h`, `plectrum-probe`, `plectrum-recorder`)**
  - Single-header `C11 / C++17 / C++20` probe ([include/plectrum/plectrum_probe.h](include/plectrum/plectrum_probe.h), **`18 ns` P50 / `28 ns` P99**) and native Rust probe (`plectrum-probe`, **`15 ns` P50 / `22 ns` P99**).
  - Dedicated per-thread **SPSC** shared-memory lanes, **drop-newest on full** (zero blocking, zero syscalls, zero seqlocks on real-time threads), pre-incremented `seq` numbers that preserve exact drop intervals, and bounded copy-before-validate in `plectrum record`.
  - Standard **MCAP** persistence with a 3-stage `Produced / Consumed / Persisted` capture-health ledger (`/plectrum/capture_health`) so recorder drops are never misdiagnosed as controller stalls.
- **First-Class Agentic Skill & Local `stdio` MCP Server ([skills/plectrum](skills/plectrum/SKILL.md), `plectrum mcp`)**
  - Built for Claude Code, Codex, Cursor, and Antigravity: inspects your repo and URDF, generates `run.json` contracts, guides progressive instrumentation, invokes deterministic MCP tools (`plectrum_inspect`, `plectrum_diagnose`, `plectrum_compare`), traces culprits back to `git diff`, and commits regression fixtures.

---

## Progressive 3-Tier Onboarding

| Tier | Integration Cost | Mechanism | Association Evidence |
|---|---|---|---|
| **Tier 0** | **0 lines of code** | Feed existing `.mcap`, `.csv`, or `.jsonl` logs + URDF into `plectrum inspect` / `diagnose` | `single_stream` (Path A) + `inferred` bounded lag window |
| **Tier 1** | **0 message-schema changes** | Propagate upstream source timestamps (`stamp_lineage`) across ROS 2 / DDS / custom messages | Deterministic timestamp-keyed `1:N` & `N:1` pairing |
| **Tier 2** | **Embed 16 B `plectrum_ctx_t`** | Emit directly from `1 kHz+` C/C++/Rust control threads via lock-free POSIX SHM (`plectrum_probe.h`) | `explicit` causal DAG + full `Produced / Consumed / Persisted` ledger |

---

## Quick Start

### 1. Build & Run Smoke Demo

Requires Rust `1.85+` (Edition 2024) on 64-bit little-endian Linux or macOS:

```bash
cargo build --release

# Run built-in multi-rate synthetic pipeline diagnosis in Markdown
./target/release/plectrum --format md demo
```

### 2. Run the Arm–Hand Blame-Game Benchmark & CI Regression Gate

[benchmark/scenarios/arm_hand_cup_knockover](benchmark/scenarios/arm_hand_cup_knockover/README.md) reproduces a classic multi-team deadlock: `v2_candidate` introduces buffering in `hand_policy` while final targets, arm lift trajectory (`250 ms`), and `hand_limiter` compliance (`2.0 rad/s`, `0` contract violations) all remain valid individually—causing the hand to close at `300 ms` (`50 ms` after lift) instead of `230 ms` (`+20 ms` lead):

```bash
cd benchmark/scenarios/arm_hand_cup_knockover

# Diagnose baseline (+20 ms closure-before-lift margin -> pass)
../../../target/release/plectrum --format md diagnose baseline.mcap --config baseline_run.json

# Diagnose candidate (-50 ms timing deficit -> cross_chain_timing_violated; limiter explained_by_contract)
../../../target/release/plectrum --format md diagnose candidate.mcap --config candidate_run.json

# Run strict replay CI gate (verifies lossless IEEE-754 root-input SHA-256, writes JUnit XML, exits 3 on regression)
../../../target/release/plectrum --format md compare baseline.mcap candidate.mcap \
  --baseline-config baseline_run.json \
  --candidate-config candidate_run.json \
  --fail-on regression \
  --junit ci-plectrum.xml
```

### 3. Offline reports, trial comparison, and VLA label audit

With `plectrum` on `PATH`, save a self-contained HTML report and a separate overlay MCAP. Open the HTML offline and load the overlay alongside the source recording in Foxglove.

```bash
plectrum diagnose recording.mcap --format html --out report.html \
  --foxglove-overlay overlay.mcap
```

For Tier-2 statistical comparison, supply compatible independent trials and keep the same `trial_id` across segments of each trial. Repeated cycles and exports count toward the same cluster. Each side can also take a [JSON trial manifest](crates/plectrum-compare/README.md).

```bash
plectrum compare b1.mcap c1.mcap \
  --baseline-trial b2.mcap --baseline-trial b3.mcap \
  --candidate-trial c2.mcap --candidate-trial c3.mcap \
  --min-trials 3 --fail-on regression
```

The [thin `plectrum_py` bindings](crates/plectrum-py/README.md) expose inspection, diagnosis, comparison and the demo in Python. The [`vla_action_clipping_dirty_labels` benchmark](benchmark/scenarios/vla_action_clipping_dirty_labels/README.md) covers clean labels, clips that require relabeling or trimming, and overspeed faults that exclude an episode.

### 4. Live `18 ns` C11 / C++17 Probe + MCAP Sidecar Capture

Start the crash-isolated recorder sidecar first (if the sidecar is absent or killed, probe calls safely degrade to fast no-ops without blocking your control loop):

```bash
./target/release/plectrum --out capture.mcap record --shm /plectrum_demo --lanes 4 --slot-count 4096 --slot-bytes 256
```

Drop [include/plectrum/plectrum_probe.h](include/plectrum/plectrum_probe.h) into any `C11`, `C++17`, or `C++20` control loop:

```cpp
#include "plectrum/plectrum_probe.h"

// Non-RT startup: attach segment, register stream, and claim one SPSC lane for this thread
plectrum_probe_t probe = plectrum_probe_attach("/plectrum_demo");
plectrum_stream_reg_t reg = {};
reg.stream_id = 1;
reg.role = PLECTRUM_STAGE;
reg.payload_kind = PLECTRUM_SCALAR_F64;
reg.max_payload_len = sizeof(double);
reg.clock_domain_id = 1;
snprintf(reg.name, sizeof(reg.name), "hand_limiter");
snprintf(reg.unit, sizeof(reg.unit), "rad");
snprintf(reg.frame, sizeof(reg.frame), "joint");
snprintf(reg.clock_domain, sizeof(reg.clock_domain), "host_monotonic");
plectrum_probe_register(&probe, &reg);

plectrum_stream_t stream = {};
plectrum_lane_t lane = {};
plectrum_probe_find(&probe, "hand_limiter", &stream);
plectrum_probe_claim(&probe, &lane);

// 1 kHz Real-Time loop (~18 ns P50, zero syscalls, drop-newest on full):
double cmd_rad = 0.25;
plectrum_ctx_t out_ctx = {};
plectrum_probe_emit(&lane, &stream, /*t_source_ns=*/-1,
                    &cmd_rad, sizeof(cmd_rad),
                    &upstream_ctx, /*parent_count=*/1,
                    /*phase_hint=*/0, &out_ctx);

// Non-RT teardown (stop emitting, release lane, detach; then SIGINT/SIGTERM `plectrum record` to seal health trailer)
plectrum_probe_release(&lane);
plectrum_probe_detach(&probe);
```

### 5. Agentic Workflow (MCP Server + Skill)

Install the skill globally with Skills CLI, or run the Codex `skill-installer` script:

```bash
npx skills add 0xLumosx/Plectrum -g -y
install-skill-from-github.py --repo 0xLumosx/Plectrum --ref main --path skills/plectrum
```

Plectrum locates the first evidenced deviation and packages the trace and contract for handoff. Use `robotics-engineering` for unclear or cross-domain execution contracts, `frame-and-calibration` for frames and calibration, `motion-retargeting` for motion mapping, and `inverse-kinematics` for constrained IK. Use `realtime-control-runtime` for queue or freshness issues, `control-response-tuning` for closed-loop dynamics, and `dataset-recording-audit` for dataset writers and labels. When commands and coordination pass and only physical feedback deviates, start with `actuation-fault-triage` to freeze power, bus and latched fault evidence before handing off to the vendor's diagnostic tool. [`0xLumosx/Luthier`](https://github.com/0xLumosx/Luthier)

Register the built-in zero-dependency `stdio` MCP server (`plectrum_inspect`, `plectrum_diagnose`, `plectrum_compare`) in your AI coding client:

```json
{
  "mcpServers": {
    "plectrum": {
      "command": "/path/to/plectrum",
      "args": ["mcp"]
    }
  }
}
```

Pair it with the workflow skill at [skills/plectrum/SKILL.md](skills/plectrum/SKILL.md) to let your coding agent generate stage contracts from URDF, run triage, pinpoint offending source changes, and wire CI gates automatically.

### 6. Package and verify Agensi

```bash
cargo build --release -p plectrum-cli
cargo run -p xtask -- pack-agensi
cargo run -p xtask -- verify-agensi --zip target/agensi/plectrum-diagnostics.zip \
  --plectrum-bin target/release/plectrum
```

Verification runs the archive with isolated standalone Python and with the local engine.

### CLI Exit Codes

| Exit Code | Meaning |
|---:|---|
| `0` | Execution succeeded (and `--fail-on` policy passed, or no `--fail-on` gate was requested) |
| `3` | Regression / CI gate triggered (`--fail-on regression \| coverage_drop \| new_hard_violation \| inconclusive`) |
| `2` | Invalid arguments, schema mismatch, or malformed trace/configuration |
| `1` | Filesystem or I/O failure (note: `--out` and `--junit` refuse to overwrite existing files to protect evidence) |

---

## Repository Layout

```text
Plectrum/
├── include/plectrum/plectrum_probe.h   # Single-header zero-dep C11/C++17/C++20 lock-free SPSC SHM probe
├── crates/
│   ├── plectrum-wire/                  # Canonical PLCTRM01 SHM ABI & 56B plectrum.obs.v1 wire codec
│   ├── plectrum-probe/                 # Native Rust lock-free SPSC SHM real-time probe
│   ├── plectrum-recorder/              # Crash-isolated POSIX SHM -> MCAP sidecar & 3-stage health ledger
│   ├── plectrum-kinematics/            # Pure-Rust tree URDF forward kinematics (with <mimic> & <limit>)
│   ├── plectrum-model/                 # Multi-rate Run/Stream/Observation model, contracts & 2-axis evidence
│   ├── plectrum-core/                  # Bounded-watermark dual-path DAG engine & CSV/JSONL/MCAP adapters
│   ├── plectrum-compare/               # Strict replay, trial comparisons and JUnit gates
│   ├── plectrum-py/                    # Thin Python bindings
│   └── plectrum-cli/                   # Unified `plectrum` CLI (`record`, `inspect`, `diagnose`, `compare`, `mcp`, `demo`)
├── skills/plectrum/                    # First-class Agentic Workflow Skill, references & report templates
├── benchmark/scenarios/                # Reproducible multi-module blame & regression benchmarks
└── docs/                               # Architecture baseline, binary wire specs & 3-way peer review records
```

## Documentation

- [Architecture & Protocol Design Baseline (v1.0 Rev 2)](docs/Plectrum-v1.0-Architecture-Design.md)
- [Binary SHM Wire & MCAP Schema Contract](docs/M1-M2-Wire-and-MCAP-Contract.md)
- [Product Positioning Consensus (vs. Python Scripts & Vendor GUIs)](docs/reviews/Product-Positioning-Three-Way-Consensus.md)
- [Initial Three-Way Architecture Peer Review & Red-Team Sign-Off](docs/reviews/v0.1-Three-Way-Peer-Review.md)

## Roadmap

- [x] **M1**: Multi-rate data model, streaming MCAP + legacy CSV/JSONL readers, bounded-watermark dual-path DAG engine, and CLI.
- [x] **M2**: `18 ns` C11/C++17 single-header SPSC SHM probe, native Rust probe, crash-isolated MCAP sidecar recorder, and 10-scenario fault-injection suite.
- [x] **M3**: Pure-Rust URDF `<mimic>` FK & automatic `<limit>` import, 4-parameter stage contracts, cross-chain coordination rules, 3-tier onboarding, stateless `compare` CI gates, `plectrum mcp`, and `skills/plectrum` v1.
- [x] **M4**: Multi-trial hardware statistical comparison (trial-clustered bootstrap + Hodges–Lehmann shift), Foxglove derived event overlay MCAP, self-contained HTML reports, thin Python bindings (`plectrum-py`), and VLA teleop action-clipping audit workflows.
- [x] **M5**: Cross-platform binary release pipeline and dual-channel packaging (GitHub + Agensi workflow pack).

## License

Plectrum follows an **Open-Core** licensing model designed for zero-friction embedding inside production and commercial robot controllers:

- **Wire Specification & Real-Time Probes** ([include/plectrum/plectrum_probe.h](include/plectrum/plectrum_probe.h), `crates/plectrum-wire`, and `crates/plectrum-probe`): Dual-licensed under **[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)** at your option—embed freely in proprietary C, C++, or Rust flight/control software with zero copyleft obligations.
- **Diagnostic Engine, Recorder, CLI & Workflow Skill Packs**: Maintained in clean-room independence with commercial-friendly dual-channel distribution roadmap (see [Architecture Design §8–§9](docs/Plectrum-v1.0-Architecture-Design.md)).
