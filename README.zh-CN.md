# Plectrum

[English](README.md) | **简体中文**

**机器人多速率跨模块控制链路的分布式调用链追踪（`OpenTelemetry`）与动作回归门禁（`pytest`）**  
*Rust 唯一确定性核心 · `18 ns` 零依赖 C/C++/Rust 实时探针 · 原生 MCAP 采集账本 · 一等公民 Agent Skill + 本地 MCP*

---

## 为什么需要 Plectrum？

在遥操作、灵巧手抓取与具身智能（VLA）控制栈中，**单次画图探索应该交给临时 Python 脚本或 Foxglove**，**电机寄存器、电流环与硬件故障码应该交给厂商上位机**。

Plectrum 专注解决两者之间的**跨模块系统集成盲区**（即厂商 SDK 入口之前的整条多速率控制链路）：

```text
遥操作 / VLA ──► 重定向 (Retarget) ──► 臂手协同 IK ──► 平滑 / 安全限幅 ──► [ 厂商 SDK ] ──► 电机执行器
└──────────────────────── Plectrum 负责追踪与门禁的多速率有向图 (DAG) ────────────────────────┘   └─ 厂商上位机 ─┘
```

1. **第一次用：5 分钟跨模块分诊定责（打破跨组甩锅僵局）**  
   当机器人没做好动作（抓空、碰倒物体、松手），厂商上位机却证明“电机在 2 ms 内精准跟随了 SDK 收到的指令、零报错”时，各模块的局部曲线往往看起来都“没问题”：
   - AI 随手写的 `pandas.merge_asof` 或降采样脚本会直接抹平 `1 kHz` 下的 `1 ms` 瞬态弹开毛刺，并在延迟抖动时配错多速率帧因果关系；
   - 普通误差脚本会把**正在按设计工作的安全限速器**误判成罪魁祸首；
   - Plectrum 直接定位 **DAG 上最早引入异常的前沿节点集合**，区分模块是**按设计合规限幅（`by_design`）**还是**真违例（`violation`）**，并精确捕获**臂-手跨链路协同时序失步**（例如手部闭合比机械臂起抬晚了 `50 ms`）。
2. **一直用：把线上事故焊死成防退化 CI 回归门禁**  
   一行 `plectrum compare baseline.mcap candidate.mcap --fail-on regression --junit report.xml` 将故障录制固化为自动化回归门禁。引擎先对根输入做无损 IEEE-754 SHA-256 等价核验，再独立审查采集覆盖率是否恶化，防止算法重构、换求解器或升级 SDK 时把修好的故障悄悄改回来。

### 清晰的产品边界

| Plectrum 是什么 | Plectrum 不是什么 |
|---|---|
| 跨阶段**因果血缘采集协议** + `18 ns` 实时安全探针（`PLCTRM01` SHM → 标准 MCAP） | 3D 可视化或通用日志浏览器（那是 Foxglove / Rerun 的主场，Plectrum 输出确定性裁决与时间轴标记） |
| 确定性 **DAG 分诊与阶段契约引擎**（首偏前沿定位、`by_design` 合规限速识别、跨链路时序判定） | 电机调参上位机、CAN/EtherCAT 总线调试器或厂商 SDK 替代品 |
| 无状态**受控回放与 CI 回归门禁**（`--fail-on`、JUnit XML）+ **一等公民 Agent Skill 与本地 `stdio` MCP** | 让大模型猜根因的黑盒助手（全部数值裁决 100% 由确定性 Rust 核心完成；Agent 负责接入编排、反查源码与固化门禁） |

---

## 核心架构（引擎 + Skill 双核驱动）

- **Rust 唯一确定性诊断核心（`plectrum-core`、`plectrum-kinematics`、`plectrum-compare`）**
  - **双路径有界流式求值**：路径 A 在各流原生高频（如 `1 kHz`）逐样本审计瞬态毛刺与保持段弹开，绝不因对齐降采样丢证据；路径 B 沿分叉/合流 DAG 追踪跨阶段因果血缘，严格受每流三重缓冲上限（默认 `2 s / 8192 帧 / 8 MiB`）约束。
  - **二维证据模型与诚实降级**：每条结论显式标注 `(value_origin: observed | derived) × (association_basis: explicit | inferred | single_stream | unavailable)` 并按最弱环节传播；缺中间观测自动退化为 `(最后正常阶段, 首个异常阶段]` 区间，跨未同步时钟域绝不伪造毫秒级延迟结论。
  - **纯 Rust 轻量 URDF 树正向运动学**：原生支持 `fixed`、`revolute`、`continuous`、`prismatic` 关节、级联 `<mimic>` 耦合关节与 `<limit>` 默认契约导入；显式区分空载（`free`）与接触物体（`object`）模式（仅凭位置/指令几何绝不宣称物理抓取成功）。
  - **硬约束优先 4 参数单步重锚阶段契约**：每步以真实 `y_{k-1}` 重锚校验 `r_max`、`bounds [lo, hi]`、`tol`、`L_max`（不维护内部仿真状态，防止漂移），配合 `cross_chain_rules` 裁决多分支动作里程碑时序。
- **`18 ns` 零依赖跨语言实时探针与隔离式采集器（`plectrum_probe.h`、`plectrum-probe`、`plectrum-recorder`）**
  - 单头文件 `C11 / C++17 / C++20` 探针（[include/plectrum/plectrum_probe.h](include/plectrum/plectrum_probe.h)，Release 实测 **`P50 = 18 ns / P99 = 28 ns`**）与原生 Rust 探针（`plectrum-probe`，**`P50 = 15 ns / P99 = 22 ns`**）。
  - 每生产线程独占 **SPSC** 共享内存车道 + **满则丢弃最新**（实时控制线程零锁、零系统调用、零动态分配、无需 seqlock）；尝试写入前递增 `seq`，精确留下丢失空洞区间；Sidecar 先有界拷贝再校验，彻底隔离进程崩溃。
  - 落盘标准 **MCAP** 并独立核算 `Produced / Consumed / Persisted` 三阶段完整性账本（`/plectrum/capture_health`），绝不把记录器丢帧误判成控制器卡顿。
- **一等公民 `Plectrum Skill` + 本地 `stdio MCP Server`（[skills/plectrum](skills/plectrum/SKILL.md)、`plectrum mcp`）**
  - 原生适配 Claude Code、Codex、Cursor 与 Antigravity：自动扫描业务仓库与 URDF 生成契约配置、按三档平滑插桩、调用 `plectrum_inspect` / `plectrum_diagnose` / `plectrum_compare` 分诊后直接定位业务代码 `git diff`，并一键固化 CI 回归夹具。

---

## 三档零摩擦冷启动接入

| 档位 | 业务代码改动量 | 接入机制 | 证据等级 |
|---|---|---|---|
| **第 0 档（零改代码）** | **0 行** | 直接拿现有 `.mcap` / `.csv` / `.jsonl` + URDF 运行 `plectrum inspect` / `diagnose` | `single_stream`（原生高频审计）+ `inferred`（有界窗口关联） |
| **第 1 档（不改消息结构）** | **0 消息定义破坏** | 复用现有 ROS 2 / DDS / 自定义消息头透传源时间戳（`stamp_lineage`） | 确定性源时间戳 `1:N` / `N:1` 跨速率关联 |
| **第 2 档（完整因果 DAG）** | **嵌入 16 B `plectrum_ctx_t`** | 在 `1 kHz+` C/C++/Rust 实时线程中调用 `plectrum_probe.h` 直写无锁 SHM | `explicit` 显式血缘 DAG + 完整三阶段采集完整性账本 |

---

## 快速上手（Quick Start）

### 1. 编译与内置演示

环境要求：64 位小端 Linux 或 macOS，Rust `1.85+`（Edition 2024）。

```bash
cargo build --release

# 运行内置多速率合成链路诊断演示（输出 Markdown 报告）
./target/release/plectrum --format md demo
```

### 2. 复现“臂-手协同碰倒杯子”跨模块分诊基准与 CI 回归门禁

[benchmark/scenarios/arm_hand_cup_knockover](benchmark/scenarios/arm_hand_cup_knockover/README.md) 复现了一个典型的跨组定责死结：`v2_candidate` 仅在 `hand_policy` 引入了缓冲延迟，灵巧手最终目标、机械臂 `250 ms` 起抬轨迹以及 `hand_limiter` 的 `2.0 rad/s` 合规限速（`0` 违例）单独看全部正常，但手部实际在 `300 ms` 才闭合（比机械臂起抬晚 `50 ms`，基线版为 `230 ms` 提前 `+20 ms` 闭合）：

```bash
cd benchmark/scenarios/arm_hand_cup_knockover

# 诊断基线版本（提前 +20 ms 完成闭合 -> pass）
../../../target/release/plectrum --format md diagnose baseline.mcap --config baseline_run.json

# 诊断候选版本（落后 -50 ms -> 触发 cross_chain_timing_violated，同时证明 hand_limiter 属于合规限速）
../../../target/release/plectrum --format md diagnose candidate.mcap --config candidate_run.json

# 运行严格回放 CI 回归门禁（无损核对 IEEE-754 根输入 SHA-256、导出 JUnit XML，检出退化以退出码 3 拦截）
../../../target/release/plectrum --format md compare baseline.mcap candidate.mcap \
  --baseline-config baseline_run.json \
  --candidate-config candidate_run.json \
  --fail-on regression \
  --junit ci-plectrum.xml
```

### 3. 离线报告、多试验比较与 VLA 标签审计

将 `plectrum` 加入 `PATH` 后，可生成离线单文件 HTML 报告和独立的覆盖层 MCAP。在 Foxglove 中将覆盖层与原始录制一起载入查看时间轴标记。

```bash
plectrum diagnose recording.mcap --format html --out report.html \
  --foxglove-overlay overlay.mcap
```

Tier-2 统计比较需要可比的独立试验。同一试验的所有片段保留同一个 `trial_id`，重复周期和导出都归入原试验簇。两侧也可以分别传入 [试验清单 JSON](crates/plectrum-compare/README.md)。

```bash
plectrum compare b1.mcap c1.mcap \
  --baseline-trial b2.mcap --baseline-trial b3.mcap \
  --candidate-trial c2.mcap --candidate-trial c3.mcap \
  --min-trials 3 --fail-on regression
```

[`plectrum_py` Python 薄绑定](crates/plectrum-py/README.md) 提供检查、诊断、比较和演示入口。[`vla_action_clipping_dirty_labels` 基准](benchmark/scenarios/vla_action_clipping_dirty_labels/README.md) 覆盖可保留的干净标签、需要重标或裁剪的合规限幅片段，以及必须剔除的超速故障录制。

### 4. `18 ns` C11 / C++17 实时探针 + Sidecar MCAP 录制

先启动独立进程采集器（若采集器未启动或意外退出，探针自动退化为极速空操作，绝不阻塞实时控制线程）：

```bash
./target/release/plectrum --out capture.mcap record --shm /plectrum_demo --lanes 4 --slot-count 4096 --slot-bytes 256
```

在 `C11`、`C++17` 或 `C++20` 控制器中直接包含单头文件 [include/plectrum/plectrum_probe.h](include/plectrum/plectrum_probe.h)：

```cpp
#include "plectrum/plectrum_probe.h"

// 非实时初始化阶段：附着共享内存段、注册数据流、为当前控制线程认领独占 SPSC 车道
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

// 1 kHz 实时控制循环（P50 ≈ 18 ns，零系统调用，环满自动丢弃最新帧并递增 seq 留痕）：
double cmd_rad = 0.25;
plectrum_ctx_t out_ctx = {};
plectrum_probe_emit(&lane, &stream, /*t_source_ns=*/-1,
                    &cmd_rad, sizeof(cmd_rad),
                    &upstream_ctx, /*parent_count=*/1,
                    /*phase_hint=*/0, &out_ctx);

// 非实时退出阶段（停止发送后释放车道并解绑；随后向 `plectrum record` 发送 SIGINT/SIGTERM 完成排空封尾）
plectrum_probe_release(&lane);
plectrum_probe_detach(&probe);
```

### 5. 配置 AI Agent 工作流（MCP + Skill）

使用 Skills CLI 全局安装，或运行 Codex `skill-installer` 的脚本。

```bash
npx skills add 0xLumosx/Plectrum -g -y
install-skill-from-github.py --repo 0xLumosx/Plectrum --ref main --path skills/plectrum
```

Plectrum 用录制和契约定位首次有证据支持的偏差。执行契约不明或涉及多个领域时交由 `robotics-engineering`，坐标系与标定交由 `frame-and-calibration`，运动映射交由 `motion-retargeting`，约束 IK 交由 `inverse-kinematics`。队列与数据时效问题交由 `realtime-control-runtime`，闭环响应交由 `control-response-tuning`，数据集写入与标签交由 `dataset-recording-audit`。当命令与协同均合规、仅物理反馈偏离时，先用 `actuation-fault-triage` 冻结供电、总线与故障锁存证据，再交接硬件厂商的诊断工具。[`0xLumosx/Luthier`](https://github.com/0xLumosx/Luthier)

在支持 MCP 的客户端（Claude Code / Codex / Cursor / Antigravity）中接入本地零外部依赖的 `stdio` 服务：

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

配合仓库内置的 [skills/plectrum/SKILL.md](skills/plectrum/SKILL.md) 技能包，即可让 Agent 自动完成 URDF 契约提取、三档插桩、跨模块分诊、源码回归定位与 CI 门禁配置。

### 6. Agensi 打包与双模式校验

```bash
cargo build --release -p plectrum-cli
cargo run -p xtask -- pack-agensi
cargo run -p xtask -- verify-agensi --zip target/agensi/plectrum-diagnostics.zip \
  --plectrum-bin target/release/plectrum
```

校验器分别以独立 Python 和本地引擎模式运行打包后的 Skill。

### CLI 退出码约定

| 退出码 | 语义说明 |
|---:|---|
| `0` | 命令正常执行完成（且未触发 `--fail-on` 门禁，或未指定门禁） |
| `3` | 触发 CI 回归门禁拦截（`--fail-on regression \| coverage_drop \| new_hard_violation \| inconclusive`） |
| `2` | 参数非法、配置/Schema 不匹配或输入轨迹格式错误 |
| `1` | 文件系统或 I/O 错误（注：`--out` 与 `--junit` 默认拒绝覆盖已有文件，防止误毁现场证据） |

---

## 仓库目录结构

```text
Plectrum/
├── include/plectrum/plectrum_probe.h   # 单头文件零依赖 C11/C++17/C++20 无锁 SPSC SHM 实时探针
├── crates/
│   ├── plectrum-wire/                  # PLCTRM01 共享内存 ABI 与 56B plectrum.obs.v1 二进制帧编解码
│   ├── plectrum-probe/                 # 原生 Rust 无锁 SPSC SHM 实时探针
│   ├── plectrum-recorder/              # 崩溃隔离 POSIX SHM -> MCAP 采集 Sidecar 与三阶段完整性账本
│   ├── plectrum-kinematics/            # 纯 Rust 树结构 URDF 正向运动学（支持 <mimic> 与 <limit> 提取）
│   ├── plectrum-model/                 # 多速率 Run/Stream/Observation 数据模型、阶段契约与二维证据等级
│   ├── plectrum-core/                  # 有界水位线双路径 DAG 诊断核心与 CSV/JSONL/MCAP 流式适配器
│   ├── plectrum-compare/               # 严格回放、多试验统计比较与 JUnit 门禁
│   ├── plectrum-py/                    # Python 薄绑定
│   └── plectrum-cli/                   # 统一 `plectrum` CLI（`record` / `inspect` / `diagnose` / `compare` / `mcp` / `demo`）
├── skills/plectrum/                    # 一等公民 Agent 工作流 Skill、排障矩阵与报告模板
├── benchmark/scenarios/                # 可复现跨模块分诊与回归基准场景（含臂-手协同碰倒杯子基准）
└── docs/                               # 架构设计基线、二进制协议精确契约与三方架构评审记录
```

## 核心设计文档

- [架构与协议设计基线（v1.0 Rev 2 · 引擎+Skill 双核聚焦版）](docs/Plectrum-v1.0-Architecture-Design.md)
- [M1 & M2 共享内存二进制线协议与 MCAP 精确契约](docs/M1-M2-Wire-and-MCAP-Contract.md)
- [产品定位三方深度复盘共识（vs Python 脚本 / vs 厂商上位机）](docs/reviews/Product-Positioning-Three-Way-Consensus.md)
- [首轮三方独立架构评审与终轮红队会签记录](docs/reviews/v0.1-Three-Way-Peer-Review.md)

## 里程碑进度

- [x] **M1**：多速率领域模型、MCAP/CSV/JSONL 流式读写、有界水位线双路径 DAG 诊断核心与 CLI。
- [x] **M2**：`18 ns` C11/C++17 单头文件无锁 SPSC SHM 探针、Rust 探针、隔离式 MCAP Sidecar 采集器与 10 项崩溃/满环故障注入压测。
- [x] **M3**：纯 Rust URDF `<mimic>` 正向运动学与默认契约导入、硬约束优先 4 参数阶段契约、跨链路协同时序规则、三档冷启动、无状态 `compare` CI 门禁、`plectrum mcp` 与 `skills/plectrum` v1。
- [x] **M4**：真机多试验分簇统计回归（按 Trial 分簇自助法 + Hodges–Lehmann 位移估计）、Foxglove 派生事件覆盖层 MCAP、单文件交互式 HTML 报告、`plectrum-py` 薄绑定与 VLA 数采动作截断审计工作流。
- [x] **M5**：跨平台静态二进制发行流水线与 GitHub + Agensi 双渠道商业技能包打包验收。

## 开源与许可策略（Open-Core）

Plectrum 采用面向机器人商业控制器零侵入友好的 **Open-Core** 许可分层：

- **线协议规范与跨语言实时探针**（[include/plectrum/plectrum_probe.h](include/plectrum/plectrum_probe.h)、`crates/plectrum-wire`、`crates/plectrum-probe`）：采用 **[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)** 双许可——可零传染风险直接嵌入任何闭源商业 C、C++ 或 Rust 机器人控制软件中。
- **确定性诊断核心、采集器、CLI 与专业工作流技能包**：保持全链路洁净室独立产权，支持 GitHub 开发者工具链与 Agensi 专业技能包双渠道演进（详见 [架构设计 §8–§9](docs/Plectrum-v1.0-Architecture-Design.md)）。
