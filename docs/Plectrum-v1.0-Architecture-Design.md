# Plectrum v1.0 架构与协议设计基线

**机器人跨模块控制链路的分布式调用链追踪（`OpenTelemetry`）与动作回归门禁（`pytest`）**  
设计基线 `2026-12-12 (Rev 2 · 引擎+Skill 双核战略聚焦版)` · 状态 **已通过（Approved Baseline · Gemini / Claude / Codex 联合会签）**  
核心技术栈：**Rust 唯一确定性核心 + C11/C++17 Header-only `18ns` 无锁实时探针 + MCAP 标准容器 + 一等公民 Agentic Workflow Skill**

> - **用户第一次用 Plectrum**，是因为动作没做好、硬件厂商上位机显示电机完美跟随指令无报错，需要快速分诊**客户自建上游链路（遥操作/VLA → 重定向 → 臂手 IK → 平滑/安全限幅 → 厂商 SDK）到底哪一段先出了偏差，且该偏差是模块故障还是按设计限幅**。
> - **用户一直用 Plectrum**，是因为由 **Skill + 引擎** 将这次故障一键固化为可重复回放的回归测试门禁，以后每次修改代码或调参都自动重跑验证，不再为同一个跨组扯皮问题付第二次上机排障成本。

---

## 1. 产品定位、护城河与洁净室宪章

### 1.1 明确生态边界：绝不重复造 Python 画图脚本，绝不碰厂商硬件底层上位机
- **主动让出的边界**：
  1. **单次探索看图让给 Python 脚本与 Foxglove**：一次性查丢帧/画单通道曲线不是独立产品壁垒（`plectrum inspect` 仅作内部采集完整性与数据预检，不作为单独商业卖点）；
  2. **硬件寄存器级调试让给灵巧手/机械臂厂商上位机**：单电机寄存器、CAN/EtherCAT 错误码、过温过流、底层 PID 电流环整定与零点标定永远是厂商主场，Plectrum 绝不介入 `厂商 SDK → 固件 → 电机` 内部调参。
- **Plectrum 独占的交叉地带（“厂商上位机 100% 失明” × “事后临时 Python 脚本无能为力”）**：
  1. **破解“所有单模块自证没病、整机配合却失败”的跨组甩锅局**：例如策略输出晚 `70 ms` + 限速器按 `2 rad/s` 合法限速需 `200 ms`，导致灵巧手 `300 ms` 才合拢、晚于机械臂 `250 ms` 提起时刻——厂商上位机看不见 SDK 之前的 5 道工序与臂手跨链路时序约束；
  2. **保住稍纵即逝的多速率因果现场**：通过 `18 ns` 无锁探针记录跨 `50 Hz → 200 Hz → 1 kHz` 的父子血缘与 `1 ms` 帧间瞬态（及 `Produced / Consumed / Persisted` 采集完整性账本），杜绝事后 pandas 重采样抹平毛刺或错配父子帧误导改错模块；
  3. **“确定性引擎 + Agentic Skill”双核协同**：底层 Rust/C++ 引擎守住数学与证据真值（技术护城河），上层 **Skill** 作为第一用户主入口，指挥 AI Coding Agent 自动扫描用户仓库生成契约配置/插桩代码、顺着引擎铁证反查具体源码与 `git diff`、并将故障焊死为 `plectrum compare --fail-on` CI 回归用例（消灭 90% 接入阻力）。
- **三档零门槛渐进接入阶梯（破解冷启动阻力）**：
  - **第 0 档（零改代码，10 分钟出首份分诊）**：直接读取既有未埋点 `rosbag2 / MCAP` 或表格，走有界时间窗 `inferred` 关联并指出缺失证据；
  - **第 1 档（零改消息结构）**：自动识别消息间原样透传的源时间戳（如 ROS 2 `header.stamp` / `t_source_ns` 精确传播）还原跨阶段血缘；
  - **第 2 档（1 kHz 实时控制环满血版）**：接入单头文件 `plectrum_probe.h` + `16 B` `plectrum_ctx_t` 显式血缘与无锁 SHM 采集。

### 1.2 行业生态对标与差异化护城河

| 对标维度 | 代表项目 | 既有项目边界 | Plectrum v1.0 的融合与护城河 |
|---|---|---|---|
| **可视化、MCAP 与 Agent 交互** | Foxglove Agents、BT Rosbag Analysis | 强于 3D/时间轴回放及 LLM 临时生成 SQL/脚本查日志，缺乏确定性运动学、因果归因与统计回归门禁 | 原生读写 **MCAP**，输出 **派生伴随 MCAP（`foxglove.Event` 标记通道）** 直接在 Foxglove 时间轴高亮首偏点，不重复造 3D GUI；内置确定性本地 **stdio MCP Server**，LLM 绝不参与阈值裁决 |
| **通信延迟追踪** | CARET、Teleop Hands Latency Analysis | 强于回调链微秒级通信/计算耗时追踪，但对几何位姿、关节限位与接触力语义完全失明 | 融合**同钟域延迟增量**与**几何/关节/接触载荷误差增量**并列双维展示，既看“慢在哪”更看“歪在哪” |
| **数据体检与质量审计** | ROS2 Bag Data Audit、LeRobot Doctor | 强于断帧、冻结帧、NaN、时钟偏斜与限位检查，不做跨阶段因果偏差归因 | `plectrum inspect` 完整吸收预检能力，并升级为 **`Produced / Consumed / Persisted` 三阶段采集完整性账本** |
| **确定性诊断与证据链** | RoboDiag Harness、Blackbox | 强调确定性规则守门与事件回放溯源 | 升级为**正交双维证据模型（数值来源 × 关联依据）** + **DAG 最早异常前沿集合定位** + 无状态 CI 门禁 |
| **遥操作与灵巧手评测** | NVIDIA Isaac Capture、XEbench | 提供遥操作采集阶段划分与跨本体接触/成功率方差评测 | 内置纯 Rust 轻量 **URDF 正向运动学（含 `mimic` 耦合关节）**、**4 参数单步重锚阶段契约**及**有物体接触夹持代理判据** |

### 1.3 洁净室与知识产权独立性宪章
- **零内部工程耦合**：从全新独立仓库建立全部协议、源码、文档与测试夹具；严禁借用任何既有内部工程的源代码、真实日志、硬件配置、标定参数或私有案例。
- **可审计数据来源**：基准测试数据全部由仓库内确定性合成与故障注入生成器产生；未来接入公开数据集或实机数据时，逐份登记来源、许可证、校准摘要与允许用途。
- **Open-Core 清晰分层**：数据协议 Schema 与机器人进程内采集探针（`plectrum-wire`、`plectrum_probe.h`、`plectrum-probe`）采用 **Apache-2.0 / MIT 双许可开源**，彻底消除客户将探针编入自有控制器的合规与锁定顾虑；核心诊断/回归引擎（`plectrum-core` 等）与高级领域任务包保留独立商业授权弹性（v1.0 不引入联网 DRM 或复杂密钥系统）。

---

## 2. 系统总体架构与代码组织

### 2.1 分层拓扑与语言边界

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│ 客户机器人实时进程（C / C++17 / C++20 / Rust，不链接 Plectrum 诊断引擎）        │
│   Control Thread A ──→ [plectrum_probe.h / plectrum-probe] ──→ SPSC Lane A  │
│   Control Thread B ──→ [零堆分配 · 无系统调用 · 满则丢弃最新]   ──→ SPSC Lane B  │
└───────────────────────────────────────┬─────────────────────────────────────┘
                                        │ POSIX SHM (shm_open + mmap; Linux 可选 memfd)
                                        ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ Rust 采集侧车 (plectrum-recorder / `plectrum record`)                        │
│   有界拷出与校验 → 时钟对采样 → CaptureHealth 账本 → 写入标准原始 MCAP (.mcap)   │
└───────────────────────────────────────┬─────────────────────────────────────┘
                                        │ 原始 MCAP / rosbag2 MCAP / 兼容 CSV·JSONL
                                        ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│ Rust 唯一确定性核心 (plectrum-core · IEEE-754 f64 · 无隐式 FMA)               │
│   L1 数据与预检 (inspect) ──→ L2 三档接入对齐 (显式血缘 / Stamp传播 / 时间窗)  │
│   L3 信号与轻量 URDF FK   ──→ L4 双路径求值 + 硬约束优先阶段契约 + 跨链路时序 │
│   L5 DAG 偏差前沿定位     ──→ L6 无状态三级 A/B 回归比较与 CI 门禁 (compare)  │
└─────────┬────────────────────┬──────────────────────┬───────────────────────┘
          ▼                    ▼                      ▼
   一等公民 Plectrum Skill   `plectrum` CLI         Foxglove 派生标记 MCAP
   + 本地 stdio MCP Server   (--fail-on / JUnit)    + HTML 报告 / PyO3 SDK
   (自动接入/追源码/固回归)                         + Agensi 专业诊断 Skill 包
```

**双核分工铁律**：所有协议校验、时间/血缘关联、正向运动学、阶段契约、跨链路时序、偏差定位与回归统计**仅用 Rust 实现唯一一份**（LLM 绝不估算阈值）；C/C++ 仅存在于“只写 POD 帧的零逻辑单头文件探针 `plectrum_probe.h`”（延后无明确消费者的引擎侧读取 C ABI）；**Plectrum Skill** 作为第一用户主入口，负责扫描用户源码自动生成配置/插桩、调用 MCP/CLI 获取确定性证据并回溯业务源码与固化回归测试。

### 2.2 仓库目录规划

```text
Plectrum/
├── Cargo.toml                      # Rust Workspace 根配置
├── CMakeLists.txt                  # C/C++17 Header-only 探针编译检查与跨语言互操作测试
├── README.md
├── README.zh-CN.md
├── LICENSE-APACHE                  # Open-Core 开源组件许可 (wire / probes)
├── LICENSE-MIT
├── include/
│   └── plectrum/plectrum_probe.h   # 单文件零依赖 C11 / C++17 兼容 18ns 实时 SHM 探针头
├── crates/
│   ├── plectrum-wire/              # [Apache-2.0/MIT] SHM 内存布局真值与 plectrum.obs.v1 帧编解码
│   ├── plectrum-probe/             # [Apache-2.0/MIT] 原生 Rust 实时无锁 SPSC 探针
│   ├── plectrum-recorder/          # Sidecar 共享内存排空器、MCAP 写入器、三阶段采集健康账本
│   ├── plectrum-model/             # Run / Stream / Observation、双维证据模型、报告 Schema
│   ├── plectrum-kinematics/        # 纯 Rust 轻量 URDF 树正向运动学 (含 mimic) 与默认限位契约提取
│   ├── plectrum-core/              # 双路径水位线引擎、硬约束优先阶段契约、跨链路时序、DAG 定位
│   ├── plectrum-compare/           # 无状态三级 A/B 回归比较、覆盖率门禁、JUnit 导出
│   ├── plectrum-py/                # PyO3 Python SDK 薄绑定
│   └── plectrum-cli/               # 单一二进制：record / inspect / diagnose / compare / demo / mcp
├── skills/
│   └── plectrum/                   # [一等公民] 核心 Agentic Workflow Skill (自动接入 / 分诊追源码 / 回归固化)
│       ├── SKILL.md
│       ├── agents/openai.yaml
│       ├── references/
│       ├── templates/
│       └── tests/                 # 独立行为评测流程、用例与评分准则
├── integrations/
│   ├── foxglove/                   # 派生伴随 MCAP (foxglove.Event) 映射与布局模板
│   └── agensi/                     # Agensi 商业化专业诊断 Skill 套件配置与打包模板
├── benchmark/
│   ├── scenarios/                  # 跨模块真实甩锅复现场景（如臂手时序失步碰倒物体）与故障注入集
│   └── expected/                   # 独立解析真值与“禁止出现的结论”断言库
├── xtask/                          # 构建辅助：pack-agensi、verify-agensi
└── docs/
    ├── Plectrum-v1.0-Architecture-Design.md
    ├── M1-M2-Wire-and-MCAP-Contract.md
    ├── reviews/v0.1-Three-Way-Peer-Review.md
    └── references/Plectrum-v0.1-Design.md
```

---

## 3. 实时探针与无锁 SHM 采集协议

### 3.1 设计红线：“诊断工具绝不反噬被测机器人”
1. **每生产线程独占一条 SPSC 车道（Per-Thread SPSC Lane）**：严禁多线程竞争同一环形队列（MPSC 中任一生产者占位未提交即崩溃会永久锁死全环）。同一生产线程可在自身车道内发送多个 `stream_id`。
2. **满则丢弃最新（Drop-Newest on Full）**：严禁覆盖未读旧槽位。在 `SPSC + 丢弃最新` 不变量下，消费者绝不会读到正在写入的槽位，从根源上消除 `seqlock`、CAS 自旋与撕裂读（torn read）。
3. **固定容量槽位（Fixed-Capacity Slots）**：会话初始化时按规格固定槽位大小（如 `256 B / 512 B / 1024 B`），无跨槽分片；每个 Stream 注册时校验最大载荷长度，超限在初始化期即拒绝注册。图像/点云不进入实时控制探针环。
4. **实时热路径零阻塞、零分配、零系统调用**：热路径不做堆分配、不做 Protobuf/压缩序列化、不调 `futex/eventfd` 系统调用（Sidecar 以 ~1 ms 轮询自适应排空）。Sidecar 未启动或崩溃退出时，探针退化为立即返回的无锁空操作（或计数丢弃），机器人控制周期不受干扰。
5. **跨平台 POSIX SHM 路径**：首版默认基于标准 `shm_open + mmap(MAP_SHARED)`，同时覆盖 **Linux（`x86_64` 与 Jetson `aarch64` 生产目标）** 与 **macOS（`aarch64` 开发与跨语言互操作 CI）**，仅支持已验证的 64 位小端平台；Linux 下在非实时附着阶段可选开启 `MAP_POPULATE` / `mlock` / `memfd_create` 优化。

### 3.2 跨语言原子语义与二进制内存布局
C11 `_Atomic`、C++17 `std::atomic<T>` 与 Rust `AtomicU64` 跨进程内存布局无通用标准担保。因此**共享内存结构内只声明显式对齐的普通 `uint64_t`**：
- **C/C++ 侧（单一 `plectrum_probe.h`）**：统一使用 GCC/Clang `__atomic_load_n` / `__atomic_store_n` 内建函数，并在编译期断言 `__atomic_always_lock_free(8, 0)` 及各字段 `offsetof`。
- **Rust 侧（`plectrum-wire` 唯一布局源）**：封装最小 `unsafe` 访问器，通过 `AtomicU64` 指针执行 `Acquire/Release` 同步，**先将槽位字节完整有界拷贝至 Sidecar 私有栈/堆缓冲区，再做长度、父引用数与 `stream_id` 合法性校验**，严禁对共享内存构造长期存活的 `&` / `&mut` 引用（彻底防范写端异常导致的 TOCTOU 未定义行为）。

```text
SHM Segment Layout:
├── Segment Header (4 KiB, 只读会话元数据 + 静态 Stream 注册表 + Sidecar 心跳)
└── Lane[0..L-1] (每条 SPSC 车道按 128 B 缓存行严格隔离，兼容 Apple Silicon 与 ARM64/x86_64):
    ├── [0..127]    Control: state(FREE/CLAIMED/DRAINING), owner_pid, owner_tid, generation
    ├── [128..255]  Producer Hot Line: write_pos (u64), dropped_total (u64)  [写端独占写]
    ├── [256..383]  Consumer Hot Line: read_pos (u64), consumer_state (u32)  [读端独占写]
    └── [384..]     Slot[0 .. N-1] (N = 2^k, 每槽固定 SlotSize 字节)

Slot Frame Layout:
├── Frame Header (32 B):
│     u32 stream_id    | u32 epoch        (数据源重启或时钟重置代次)
│     u64 seq          (来源观测序号：尝试采集前即递增！与已发布槽位数 write_pos 严格区分)
│     u64 t_source_ns  (CLOCK_MONOTONIC 纳秒时戳)
│     u32 payload_len  | u16 parent_count (<= 4) | u16 flags (PARENT_OVERFLOW 等)
├── ParentRef[parent_count] (每项 16 B: u32 stream_id, u32 pad_or_flags, u32 epoch, u32/u64 seq 紧凑编码 -> 固定 16B {u32 stream_id, u32 epoch, u64 seq})
└── Payload[payload_len]    (纯 POD 标量 / f64 数组，不携带重复字符串)
```

> **关键设计（`seq` 与 `write_pos` 分离）**：当探针尝试记录第 `100, 101, 102` 帧且 `101` 因环满被丢弃时，`seq` 仍在写入检查前递增。Sidecar 读到 `100 -> 102` 的序号空洞并与 `dropped_total` 交叉核对，即可将“采集过载丢帧”精确定位到样本区间，直接无缝接入引擎的区间退化机制。跨线程传递血缘仅需在业务内部消息中附带 16 B POD 上下文 `{u32 stream_id, u32 epoch, u64 seq}`。

### 3.3 三阶段采集完整性账本与 MCAP 映射合同
为防止“Sidecar 已推进 `read_pos` 但在刷盘前崩溃，此时 `dropped_total == 0` 却永久丢帧”的静默假阳性，采集完整性必须独立核算三项状态：
1. **`Produced`**：探针产生并尝试写入的 `(stream_id, epoch, seq)` 范围及探针侧 `dropped_total`；
2. **`Consumed`**：Sidecar 成功拷出并通过结构校验的帧范围；
3. **`Persisted`**：已刷入有效 MCAP Chunk 并写入尾部摘要校验的帧范围。异常中断未封尾的 MCAP 文件，尾部完整性一律降级标记为 `truncated / inconclusive`。

**MCAP 持久化规范**：
- 每个业务 `Stream` 映射为独立 MCAP Channel（静态单位、参考系、阶段角色、时钟域存入 Channel Metadata）；另设 `/plectrum/run_config`、`/plectrum/clock_sync` 与 `/plectrum/capture_health` 专用通道。
- 因 MCAP 标准 `Message.sequence` 仅为 `uint32`，完整 `u64 seq`、`u32 epoch`、`t_source_ns` 及 `parents` 列表完整封装于 Plectrum 版本化 Protobuf 消息载荷内。
- **原始证据不可变原则**：Foxglove 诊断事件（`foxglove.Event` / 异常区间标记）一律输出至独立的**派生伴随 MCAP 文件（如 `*.plectrum-overlay.mcap`）**，绝不原地篡改原始录制 MCAP。

---

## 4. 多速率数据模型、时钟域与正交证据体系

### 4.1 三层核心数据抽象（取代原 v0.1 扁平单指表格）
- **`Run`**：实验身份（`run_id`, `trial_id`）、处理拓扑 DAG（控制阶段节点与有向依赖边；**物理 `feedback` 作为独立观测流建模，绝不混同为软件处理链末端节点**）、机器人模型摘要（URDF SHA-256）、阶段契约配置、任务判据配置及受控变量声明（`provenance`）。
- **`Stream`**：数据流标识、阶段/反馈角色、信号类型（关节状态 `q/dq/effort`、三维点/SE(3) 位姿、标量、离散事件）、物理单位、参考坐标系与所属时钟域 `clock_domain_id`。
- **`Observation`**：`(stream_id, epoch, seq)` 唯一身份、三类纳秒时间戳（`t_source_ns` 源采样/生成时刻、`t_emit_ns` 发布时刻、`t_ingest_ns` 采集接收时刻，缺失项显式置空）、显式父引用列表 `parents: [(stream_id, epoch, seq)]`（天然支持 `1:N` 插值放大、`N:1` 滤波/取最新值与 `M:N` 多源融合 IK）及强类型数值载荷。
- **向下兼容**：原 v0.1 的 `trace.csv` / `trace.jsonl` 通过内置兼容适配器无损映射为一对一显式血缘的 `Stream + Observation`。

### 4.2 时钟域（Clock Domains）与时间比较边界
彻底分离“**是否因果同源**”与“**是否同一时间轴可比**”：
- 每个 `ClockDomain` 声明基准类型与相对参考域的已知偏移及不确定度上界 $U_d$（v1.0 消费已声明或成对采样的偏移界，不自建分布式时钟同步守护进程）。
- 仅当两事件同属一单调时钟域，或跨钟域同步不确定度 $U \le U_{\max}$ 时，才输出毫秒/微秒级延迟指标，并同时附上连续采样区间决定的真实跨越误差界（例如 20 ms 采样下的离散首达标差不能冒充精确连续跨越延迟）。

### 4.3 正交双维证据模型与最弱环节传播
单一直线枚举无法同时表达“确定性 URDF 运动学派生值 + 无埋点时间窗推断关联”。每条指标与发现（Finding）采用**正交双维证据标签 + 独立假设列表**：

| 证据维度 | 取值 | 严格定义 |
|---|---|---|
| **数值来源 (`value_origin`)** | `observed` \| `derived` | `observed` 为原始采集通道直接读数；`derived` 为由原始读数经已声明确定性公式/模型（如带 SHA-256 的 URDF FK、目标轨迹滞回分段）算出的派生量 |
| **关联依据 (`association_basis`)** | `explicit` \| `inferred` \| `single_stream` \| `unavailable` | `explicit` 为显式血缘 ID 链证明的同源依赖；`inferred` 为无埋点存量日志（如既有 `rosbag2`）经有界时间窗口关联得出的匹配（强制披露窗口参数与时间不确定度）；`single_stream` 为无需跨流关联的单通道自身检查 |
| **待验假设 (`hypotheses[]`)** | 结构化假设项 + 下一步区分实验 | 候选物理或代码解释放入 `hypotheses[]`，`root_cause` 在首版恒为 `null` |

**最弱环节传播铁律**：复合结论的采信等级严格取所有输入环节的最低等级——建立在 `inferred` 时间窗关联之上的 `derived` 运动学误差，其跨阶段归因等级依然受限于 `inferred`，绝不混入确定性同源观测结论。

---

## 5. 诊断引擎核心算法

### 5.1 严禁预降采样：同一原始流的双路径并行求值
针对“50 Hz 目标 + 1 kHz 指令在两次目标采样点之间发生 1 ms 瞬态弹开毛刺”的典型场景，引擎严禁将高频流先降采样到目标频率，而是并行运行两条求值路径：
1. **路径 A（高频原始信号与契约路径，逐样本 $O(1)$ 状态机）**：扫描每一帧有效观测，跟踪区间极值/峰峰值、采样缺口、持续越界与滞回恢复事件（要求满足幅度滞回与最短驻留时间 `min_duration_ns` 防临界噪声抖动），并执行单步阶段契约检查。
2. **路径 B（跨阶段血缘与窗口跟踪路径）**：
   - 有显式血缘时按 `parents` DAG 精确追踪同源目标与各阶段输出；
   - 无埋点存量数据在满足时钟条件时，按声明的滞后补偿窗口 $W_i = [t_i + \delta_s - \epsilon_-, t_i + \delta_s + \epsilon_+)$ 选取匹配样本（一对一判据禁止跨窗口复用同一输出，出现歧义直接降级）。

### 5.2 有界流式水位线（Watermark）与内存上限合同
引擎核心以**带保守水位线的有界前瞻事件流迭代器**实现（批处理文件只是流式迭代直至 EOF 排空的特例）：
- 数据源水位线 $WM_s = H_s - L_s - U_s$（最大已见事件时间减去乱序预算 $L_s$ 与时钟误差上界 $U_s$）；规则水位线 $WM_{\text{rule}} = \min_{s \in \text{Deps}} WM_s$。仅当窗口右边界被 $WM_{\text{rule}}$ 越过时关闭窗口。
- 超预算迟到样本保留计数并将受影响窗口降级；失活断流源超时后仅使依赖它的判据以缺失关闭。
- **硬性内存上限**：每条活跃 Stream 缓冲受“时间跨度、样本条数、字节数”三重封顶；已完成窗口与超出活跃范围的血缘索引立即驱逐释放，原始全量数据由磁盘 MCAP 承载，杜绝长时运行内存泄漏。

### 5.3 纯 Rust 轻量 URDF 正向运动学（含 `mimic` 关节）
真实灵巧手与机械臂的限幅（`limited`）和指令（`command`）多处于关节空间。`plectrum-kinematics` 内置零外部 C++ 依赖的确定性 `f64` URDF 树形正向运动学：
- 原生支持 `fixed`、`revolute`、`continuous`、`prismatic` 以及灵巧手/平行夹爪广泛使用的线性耦合 **`<mimic joint="..." multiplier="..." offset="..."/>` 关节**。
- 同时输出**关节空间指标**（位置限位余量、速度饱和状态）与**任务空间派生量**（指定指尖/末端参考点在目标坐标系下的三维坐标、欧氏间距 `aperture_mm` 及侧向剪切错位向量）。遇到闭链或不支持的关节类型显式报错拒绝派生，绝不静默跳过。

### 5.4 硬约束优先的 4 参数单步重锚阶段契约（解决“限速器背锅”与“超速漏报”双重问题）
限速器、平滑器与安全钳位按设计就会在快速目标阶跃时产生滞后。每个阶段可在其**原生声明空间**（优先支持从 URDF `<limit>` 自动提取默认关节上下界与最大角速度，免手填）配置最小 4 参数契约 `(r_max, bounds[lo, hi], tol, L_max)`。

对当前阶段输出 $y_k$（时间步长 $\Delta t_k$ 由本阶段相邻观测确定）及其上游输入 $u_k$，**必须按“先硬约束、后跟踪与契约解释”的严格次序独立计算**（防止限速器失效超速跳变追上目标时因 $|y_k - u_k| \le \text{tol}$ 被误判为正常跟踪！）：
1. **第一步：独立检查单步速度与位置上下界硬约束**：
   - 若 $|y_k - y_{k-1}| > r_{\max}\Delta t_k + \text{tol} \implies \texttt{VIOLATION \{OVERSPEED\}}$；
   - 若 $y_k < \text{lo} - \text{tol}$ 或 $y_k > \text{hi} + \text{tol} \implies \texttt{VIOLATION \{OUT\_OF\_BOUNDS\}}$；
2. **第二步：在硬约束合法的前提下，以真实前一输出 $y_{k-1}$ 单步重锚起算允许包络**：
   $$\hat{y}_k = \operatorname{clamp}\!\big(y_{k-1} + \operatorname{clip}(u_k - y_{k-1},\ -r_{\max}\Delta t_k,\ +r_{\max}\Delta t_k),\ \text{lo},\ \text{hi}\big)$$
   - 若 $|y_k - u_k| \le \text{tol} \implies \texttt{TRACKING}$；
   - 若 $|y_k - \hat{y}_k| \le \text{tol} \implies \texttt{BY\_DESIGN \{RATE\_LIMITED | SATURATED\}}$（同时可标记该时间段存在“上游目标与实际受限执行脱节”，服务 VLA 数采标签一致性审计）；
   - 其余且持续达最短驻留时间 $\implies \texttt{VIOLATION \{UNEXPLAINED\_LAG | WRONG\_DIRECTION\}}$。

**双层报告原则**：若最终任务未按时达成，但 `limited` 全程处于 `BY_DESIGN`，报告必须**同时保留“最终任务失败（Fail）”与“限速阶段符合设计契约（`deviation_explained_by_contract`：上游请求速率超过契约上限 $r_{\max}$）”两项事实**——既不掩盖任务失败，也不冤枉正常工作的限速器。严禁从同一份被测数据自动拟合参数回填契约。

### 5.5 DAG 异常前沿定位、完整事件生命周期与跨链路协同时序约束
- **DAG 最早异常前沿集合**：在存在并行分支的 DAG（如 `Retarget -> {Arm_IK, Hand_Policy} -> ...`）中输出**最早可证异常前沿节点集合（Minimal Failing Frontier Set）**及每条上游路径上的 `(last_passing_stage, first_failing_stage]` 半开区间与缺失节点列表。
- **逐段增量贡献与完整生命周期**：固定输出相邻阶段增量变化 $\Delta e_s$，并显式记录 `DeviationEntered -> Recovered -> ReEntered` 事件序列。
- **跨链路任务协同时序约束（Cross-Chain Timing Constraints）**：
  专门解决“机械臂与灵巧手各自单链路均正常，但整机配合失步把物体碰倒”的高频系统故障。支持声明锚定于同一可比时钟域的跨流里程碑时序断言：
  $$t_{\text{milestone}}(S_A) + \Delta t_{\text{margin}} \le t_{\text{trigger}}(S_B)$$
  例如：*“灵巧手指令/反馈达到闭合阈值（$\le \text{closed\_max}$）的时刻，必须比机械臂提起触发时刻（如 `arm_z` 或提起标志越过阈值）至少早 `margin_ms`”*。违例时自动结合两侧 DAG 与阶段契约指出是哪一条分支的哪一阶段引入了关键时序退化。

### 5.6 内置领域任务能力（编译期强类型 Trait，通用优先）
1. **`TrajectoryTracking` & 跨链路协同检查（通用主力）**：无需四阶段捏合标签，覆盖任意多通道关节空间、平行夹爪、机械臂/手腕位姿与跨设备时序配合，结合 URDF FK 同步核查关节空间限幅与末端空间偏差。
2. **`DexterousPinch`（灵巧手遥操作标杆场景）**：支持显式阶段标签与可选目标滞回分段；`contact_mode: free | object { width_mm? }` 必须显式声明（严禁因未闭合自动切模式洗白阻挡故障），无外部结果证据时 `grasp_success` 恒为 `null`（延后手型强耦合的复杂打滑猜测，先在真机数据上做实最小闭环）。

---

## 6. 无状态三级 A/B 回归比较与 CI 门禁

`plectrum compare` 不依赖任何本地数据库状态，按可比性证据自动路由至三个严格隔离的比较等级，并统一采用“候选版 − 基线版”差值方向与反加权总分原则：

| 等级 | 准入条件 | 比较方法与统计合同 | 允许的结论边界 |
|---|---|---|---|
| **Tier 1 · 严格回放级 (`StrictReplay`)** | 任务、模型、评判配置及**共享被测输入流集合的无损 IEEE-754 二进制规范化摘要**完全一致（排除受控变更项本身，彻底修复原 v0.1 六位小数舍入哈希失配漏洞） | 逐周期、逐样本确定性配对差值、新增/消除违例事件对照、阶段增量差异 | 允许输出受控算法回归改善或退化结论 |
| **Tier 2 · 真机实验统计级 (`ExperimentalTrialComparison`)** | 任务定义、本体配置与评价标准一致，但来自存在自然波动的多次真实设备/人工重复试验 | **严禁把单次连续 500 周期当作 500 个独立样本（防伪重复）**：以**独立试验 `trial_id`** 为分簇重采样单位（Cluster Bootstrap by Trial，固定随机种子），计算非配对 **Hodges-Lehmann 中位数位移**（或显式配对台架设计的配对差）及置信区间、跨试验标准差 $\sigma$；独立试验数低于 `N_min` 时强制判 `inconclusive` | 输出带置信区间的统计改善/退化判定 |
| **Tier 3 · 描述性并列对照 (`DescriptiveComparison`)** | 关键配置、模型、阈值或输入条件不一致或无法核实 | 仅并列展示两侧事实指标与环境差异列表 | **严禁输出任何受控改进或退化归因** |

**覆盖率恶化独立门禁**：比较报告同时输出“共同可评价子集差值”与“双方有效覆盖率/丢失率/未定率变化”。若候选版因丢帧或异常中断导致可评价覆盖率下降超过阈值，**独立触发回归告警/门禁失败**，绝不允许“丢掉最难片段导致平均误差下降”伪装成算法优化。CLI 支持 `--fail-on <policy>` 与 JUnit XML 输出直接接入 CI 流水线。

---

## 7. 接口、生态集成与双渠道商业交付

### 7.1 统一数值确定性合同
全核心统一使用 IEEE-754 `f64`，禁用 fast-math 与任何隐式 FMA 融合乘加，固定数组归约与稳定排序次序，浮点数序列化采用 `ryu` 最短无损往返表示，确保 `x86_64` 开发机/服务器与 `aarch64`（Jetson / Apple Silicon）对同一输入产出的报告满足跨入口、跨架构确定性一致。

### 7.2 CLI、本地 MCP Server 与一等公民 Plectrum Skill
1. **单一原生二进制 `plectrum`**：
   - `plectrum record --shm <session> --out raw.mcap`：启动 Rust 采集 Sidecar；
   - `plectrum inspect <trace> [--config run.json]`：采集三阶段完整性与预检；
   - `plectrum diagnose <trace> [--config run.json] [--format json|md|html] [--foxglove-overlay overlay.mcap]`：单次确定性分诊；
   - `plectrum compare <baseline> <candidate> [--baseline-config ...] [--candidate-config ...] [--fail-on regression|coverage_drop|new_hard_violation] [--junit ci.xml]`：无状态三级回归比较与 CI 门禁；
   - `plectrum mcp`：启动轻量本地 **stdio MCP Server**（暴露 `plectrum_inspect`、`plectrum_diagnose`、`plectrum_compare` 三个确定性 Tool），供 Claude Code、Codex、Cursor、Antigravity 等 Agent 零损耗直调；
   - `plectrum demo`：内存生成确定性多速率故障注入样例。
2. **一等公民 `skills/plectrum`（第一用户主入口，与引擎在 M3 同步交付）**：
   - **工作流 ① 零门槛自动接入（`Auto-Onboard & Instrument`）**：Agent 自动扫描用户的机器人代码库、URDF 与既有 `rosbag2 / MCAP`，免手写生成 `run.json` DAG 与阶段契约配置，或按第 1/2 档标准在 C++/Rust 控制边界安全插入 `plectrum_probe.h`；
   - **工作流 ② 确定性分诊与源码追凶（`Triage & Code Localization`）**：强制通过 `plectrum mcp` / CLI 获取确定性偏差前沿、阶段契约状态与跨链路时序差（严禁 LLM 自行写脚本猜阈值），明确区分“移交厂商上位机的硬件问题”与“上游软件链路问题”，并直接关联业务仓库源码与 `git diff` 定位问题代码；
   - **工作流 ③ 一键回归焊死（`Lock-in Regression`）**：修复后自动将本次故障录制沉淀为可重复执行的 `plectrum compare --fail-on` 回归门禁。

### 7.3 GitHub 独立 Toolkit + Agensi 专业诊断 Skill 双渠道飞轮
- **GitHub 渠道（`plectrum` Open-Core Toolkit）**：开源协议与 `18 ns` 探针 + 原生 CLI/MCP 引擎 + 基础开发 Skill，打造跨模块动作回归的事实标准与技术壁垒（确保无人能仅靠抄走提示词复刻核心能力）。
- **Agensi 渠道（`plectrum-diagnostics.zip` 专业工作流 Skill 套件）**：基于 `skills/plectrum` 与高级行业排障手册（臂手协同时序分诊、限速契约冲突调优、VLA 遥操作数采限幅脏标签清洗等），通过 `cargo xtask pack-agensi / verify-agensi` 一键构建合规纯文本 ZIP。

---

## 8. 45 场景故障注入基准与 M1–M5 实施里程碑

### 8.1 独立合成与故障注入验收矩阵（30 原有升级 + 15 新增核心场景）
所有基准答案由注入器解析真值独立给出，每个场景同时断言**必须检出的证据**与**严禁越界得出的结论**：
- **保留并升级原 30 场景**：正常与阈值等号临界（5）、任务失败（6）、跨阶段定位与恢复（5）、记录质量异常（6）、A/B 比较（5）、证据不足（3）。
- **新增 15 个真实机器人通信与统计防坑场景**：
  1. **高频瞬态毛刺**：50 Hz 目标间 1 kHz 指令出现 1 ms 弹开越界，路径 A 必捕获；
  2. **1:N 与 N:1 多速率血缘追踪**：插值放大与滤波降采样不伪造 1:1 样本；
  3. **异常 → 下游恢复 → 再次异常**：完整输出三段生命周期事件；
  4. **DAG 并行双分支同时越界**：输出异常前沿集合而非顺序单点；
  5. **限速器按设计工作（`BY_DESIGN`）vs 限速器超速违例（`VIOLATION`）**：精准区分目标过快与模块故障；
  6. **临界噪声抖动与滞回防抖**：阈值边界微幅震荡不刷屏误报多次意外张开；
  7. **`free` vs `object` 接触模式对照反例**：同一份 8 mm 停滞+电流升高数据在 `free` 下判 `FAIL`、在 `object` 下判 `blocked_contact_consistent` 且 `grasp_success == null`；
  8. **URDF `mimic` 耦合关节运动学等价性**：关节空间输入与三维指尖坐标模式结果一致；
  9. **SHM SPSC 持续满载丢弃最新**：控制端不阻塞，`seq` 空洞与 `dropped_total` 精确吻合；
  10. **Producer 写半帧崩溃 / 数据源 `epoch` 重启**：Sidecar 不读撕裂帧、新旧序号不串线；
  11. **Sidecar 释放槽位后落盘前崩溃**：`Persisted < Consumed`，尾部标为 `inconclusive` 绝不误报完整；
  12. **乱序到达与超水位线迟到**：水位线内正确重排，超预算迟到触发显式降级；
  13. **A/B 浮点舍入边界对抗样本**（`29.9999996` vs `30.0000000`）：消除原六位小数哈希误配；
  14. **真机单试验连续多周期自相关（防伪重复）**：独立试验数 `< N_min` 时拒绝输出泛化置信区间；
  15. **覆盖率恶化伪装误差下降**：候选版丢失高难片段时独立触发覆盖率回归门禁。

### 8.2 五阶段实施路线图（M1–M5 · 战略聚焦重排后）

| 里程碑 | 状态 | 核心交付物 | 关键验收门禁（Definition of Done） |
|---|---|---|---|
| **M1 · 协议与双路径流式核心** | **已完成 ✅** | `plectrum-model`、MCAP/CSV/JSONL 读写、有界水位线双路径求值引擎、`inspect/diagnose/demo` CLI | 手算基准、缺口区间退化、独立时钟反例、`73 ms` 高频瞬态毛刺、DAG 并行前沿与三重内存上限测试全绿 |
| **M2 · 18ns 实时探针与 SHM 采集** | **已完成 ✅** | 单文件 `plectrum_probe.h`（C11/C++17/20）、`plectrum-probe`、每线程 SPSC POSIX SHM、`plectrum-recorder`、三阶段完整性账本 | 实测热路径 C++17 `P50=18ns/P99=28ns`、Rust `P50=15ns/P99=22ns`；10 项崩溃/满载/回绕压测与 C++17→SHM→MCAP→CLI 端到端全绿 |
| **新 M3 · 核心分诊+回放回归闭环 & Skill v1** | **已完成 ✅** | ① `plectrum-kinematics`（URDF + `mimic` + 默认限位契约提取）；② 硬约束优先 4 参数阶段契约 + **跨链路协同时序约束** + 三档冷启动（含源时间戳血缘透传适配）；③ **提前落地的 `plectrum compare`（Tier-1 严格回放对比 + 覆盖率门禁 + `--fail-on` / JUnit）** + 本地 stdio `plectrum mcp`；④ **一等公民 `skills/plectrum`（自动接入 / 分诊追源码 / 回归固化三大工作流）** | 跑通“臂 `250ms` 提起 vs 手因策略晚 `70ms` + 合法限速至 `300ms` 闭合导致碰倒物体”的完整跨模块分诊与 `compare` 回归拦截闭环；通过 `CLI + MCP + Skill` 端到端 77 项测试实测 |
| **新 M4 · 真机多试验统计、可视化协同与数采审计** | **已完成 ✅** | Tier-2 真机多试验分簇统计比较（Cluster Bootstrap + Hodges-Lehmann 位移）、Foxglove 派生时间轴标记 MCAP、单文件交互式 HTML 报告、按需 `plectrum-py` Python 绑定及 VLA 数采“限幅饱和脏标签”专项 Skill 工作流 | 多试验防伪重复统计与覆盖率恶化门禁全绿；Foxglove 叠加层与交互 HTML 报告开箱即用 |
| **新 M5 · GitHub + Agensi 双渠道商业发布** | **已完成 ✅** | 跨平台预编译发行流水线（Linux `x86_64` / Jetson `aarch64` / macOS）、`integrations/agensi` 商业工作流套件及 `xtask pack-agensi / verify-agensi` | GitHub 独立安装体验与 Agensi 纯文本合规打包校验双双通过 |
