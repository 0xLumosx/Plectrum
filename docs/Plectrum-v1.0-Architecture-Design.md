# Plectrum v1.0 架构与协议设计基线

**面向机器人多速率数据链路的可追溯任务诊断与回归评估引擎**  
设计基线 `2026-12-12` · 状态 **已通过（Approved Baseline · Gemini / Claude / Codex 联合会签）**  
核心技术栈：**Rust 唯一诊断核心 + 稳定 C ABI + C11/C++17 Header-only 无锁实时探针 + MCAP 标准容器**

> 给定机器人控制与遥操作链路在多个异步、多速率阶段上的原始记录，在不侵入实时控制闭环的前提下无损采集证据，指出最早可证的任务偏差节点集合与阶段契约状态，严格划清观测事实与待验假设的边界，并在受控回放或真机多试验统计门禁下评估修改前后的表现变化。

---

## 1. 产品定位、护城河与洁净室宪章

### 1.1 为什么重构 v0.1
原 `v0.1` 基线确立了极具商业价值的**认识论与证据纪律**（观测事实与根因推测解耦、缺口区间退化、`pass / fail / inconclusive` 三态判定、反加权总分的受控 A/B 比较），但其工程载体受限于“单文件 `<20 KB` 纯 Python 标准库 + 强制上游按 `sample_id` 1:1 预对齐的离线 CSV + 单手单指对标量间距 `aperture_mm`”。

在真实机器人系统中，遥操作输入（50–120 Hz）、重定向/逆运动学（100–250 Hz）、限速与安全滤波（500–1000 Hz）以及电机/总线反馈（500–1000 Hz）天然构成**多速率、异步、有向无环图（DAG）通信链路**。Plectrum v1.0 升级为**通用、高性能、长期可商业化的原生机器人诊断底座**，以“灵巧手遥操作捏合（Dexterous Pinch）”与“通用多通道轨迹跟踪（Trajectory Tracking）”作为首批内置领域任务包。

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
│   L1 数据与体检 (inspect) ──→ L2 时钟域与血缘/时间窗对齐 (align + Watermark)   │
│   L3 信号与轻量 URDF FK   ──→ L4 双路径求值 + 4参数阶段契约 + 任务状态机       │
│   L5 DAG 偏差前沿定位     ──→ L6 无状态三级 A/B 回归比较与分簇统计 (compare)   │
└─────────┬──────────────┬──────────────┬─────────────────┬───────────────────┘
          ▼              ▼              ▼                 ▼
     `plectrum` CLI   本地 stdio    稳定 C ABI &       派生伴随 MCAP (Foxglove)
     (--fail-on CI)   MCP Server   PyO3 Python 轮子   + Agensi 双模式诊断 Skill
```

**单一真值铁律**：所有协议校验、时间/血缘关联、正向运动学、阶段契约、任务状态机、偏差定位与回归统计**仅用 Rust 实现唯一一份**。C/C++ 仅存在于“只写 POD 帧的零逻辑单头文件探针”或消费 C ABI；Python（`PyO3 + maturin abi3`）与 Agent Skill 均为零判据逻辑的薄封装层。

### 2.2 仓库目录规划

```text
Plectrum/
├── Cargo.toml                      # Rust Workspace 根配置
├── CMakeLists.txt                  # 仅供 C/C++17 Header-only 探针编译检查与跨语言互操作测试
├── README.md
├── LICENSE-APACHE                  # Open-Core 开源组件许可 (wire / probes)
├── LICENSE-MIT
├── proto/
│   └── plectrum/v1/trace.proto     # 原生 MCAP 消息与元数据 Schema 定义
├── include/
│   └── plectrum/plectrum_probe.h   # 单文件零依赖 C11 / C++17 兼容实时 SHM 探针头
├── crates/
│   ├── plectrum-wire/              # [Apache-2.0/MIT] SHM 内存布局真值 (cbindgen 校验)、帧编解码
│   ├── plectrum-probe/             # [Apache-2.0/MIT] 原生 Rust 实时无锁 SPSC 探针
│   ├── plectrum-recorder/          # Sidecar 共享内存排空器、MCAP 写入器、采集健康账本
│   ├── plectrum-model/             # Run / Stream / Observation、双维证据模型、报告 JSON Schema
│   ├── plectrum-kinematics/        # 纯 Rust 轻量 URDF 树正向运动学 (含 mimic 耦合关节)
│   ├── plectrum-core/              # 双路径流式水位线引擎、阶段契约、DAG 定位、Pinch & Tracking 任务包
│   ├── plectrum-compare/           # 无状态三级 A/B 比较、分簇 Bootstrap、覆盖率门禁
│   ├── plectrum-ffi/               # 最小不透明句柄 C ABI (libplectrum)
│   ├── plectrum-py/                # PyO3 Python SDK 薄绑定
│   └── plectrum-cli/               # 单一二进制：inspect / record / diagnose / compare / demo / mcp
├── integrations/
│   ├── foxglove/                   # 派生伴随 MCAP (foxglove.Event) 映射与布局模板
│   └── agensi/                     # Agensi 合规纯文本 Skill 源码 (SKILL.md / references / templates / scripts)
├── benchmark/
│   ├── generators/                 # 45 个确定性动作、多速率通信与故障注入生成器
│   └── expected/                   # 独立解析真值与“禁止出现的结论”断言库
├── xtask/                          # 构建辅助：cbindgen 布局校验、pack-agensi、verify-agensi
└── docs/
    ├── Plectrum-v1.0-Architecture-Design.md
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

### 5.4 最小 4 参数单步重锚阶段契约（解决“限速器背锅”问题）
限速器、平滑器与安全钳位按设计就会在快速目标阶跃时产生滞后。为区分“模块按设计限速”与“模块自身故障”，同时避免把契约写成会累积漂移的复杂控制器仿真器，每个阶段在其**原生声明空间**（如关节空间）配置最小 4 参数契约 `(r_max, bounds[lo, hi], tol, L_max)`：

对当前阶段输出 $y_k$（时间步长 $\Delta t_k$ 由本阶段相邻观测确定）及其上游输入 $u_k$，**每一步均以真实前一输出 $y_{k-1}$ 重新起算单步允许包络**：
$$\hat{y}_k = \operatorname{clamp}\!\big(y_{k-1} + \operatorname{clip}(u_k - y_{k-1},\ -r_{\max}\Delta t_k,\ +r_{\max}\Delta t_k),\ \text{lo},\ \text{hi}\big)$$
- $|y_k - u_k| \le \text{tol} \implies \texttt{TRACKING}$；
- $|y_k - \hat{y}_k| \le \text{tol} \implies \texttt{BY\_DESIGN \{RATE\_LIMITED | SATURATED\}}$；
- 其余且持续达最短驻留时间 $\implies \texttt{VIOLATION \{OVERSPEED | OUT\_OF\_BOUNDS | UNEXPLAINED\_LAG | WRONG\_DIRECTION\}}$。

**双层报告原则**：若最终任务未按时闭合，但 `limited` 全程处于 `BY_DESIGN`，报告必须**同时保留“最终任务未闭合（Fail）”与“限速阶段符合设计契约（`deviation_explained_by_contract`：目标请求速率超过契约上限 $r_{\max}$）”两项事实**——既不掩盖任务失败，也不冤枉正常工作的限速器。严禁从同一份被测数据自动拟合参数回填契约（防循环论证）。

### 5.5 DAG 异常前沿定位与完整事件生命周期
- **DAG 最早异常前沿集合**：在存在并行分支的 DAG（如 `Target -> {IK, Filter} -> Merge`）中，不再按配置文件书写顺序强选唯一首偏阶段，而是输出**最早可证异常前沿节点集合（Minimal Failing Frontier Set）**及每条上游路径上的 `(last_passing_stage, first_failing_stage]` 半开区间与缺失节点列表。
- **逐段增量贡献**：除相对目标的总误差外，固定输出相邻阶段间的增量变化 $\Delta e_s$，防止多段累积微偏全由最后越界的一段背锅。
- **完整偏离生命周期**：显式记录 `DeviationEntered -> Recovered -> ReEntered` 事件序列（彻底修复 `proposal` 异常、`limited` 恢复、`command` 再次异常时的信息折叠漏洞）。

### 5.6 首批双内置领域任务包（编译期强类型 Trait，不引入脚本 DSL）
1. **`DexterousPinch`（灵巧手捏合诊断包）**：
   - 支持从目标轨迹带滞回与驻留时间自动推导 `approach -> closure -> hold -> release` 阶段（`value_origin: derived`；若用户提供显式阶段标签则优先采用并校验分歧；支持中途切入或中断周期的优雅降级）。
   - **自由闭合 vs 有物体接触夹持双模式（防循环洗白铁律）**：`contact_mode: free | object { width_mm: [w_min, w_max]? }` **必须由任务配置或周期标签显式声明，严禁因间距未闭合自动切换模式**（必备验收反例：同一份停在 8 mm 且电流升高的记录，在 `free` 模式下必须判阻挡失败 `FAIL`，在 `object` 模式下才可判接触一致）。
   - **`object` 模式接触代理谓词**：取同周期 `approach` 段自由运动电流中位数 `I0` 与 `MAD` 建立周期内免标定基线；双指均满足位置停滞 `STALL`（$|v_{\text{fb}}| \le v_\epsilon$ 持续 $\ge T_{\min}$ 且闭合方向 `cmd - fb >= g_min`）与负载上升 `LOAD`（$I - I_0 \ge \max(k\cdot\text{MAD}, \Delta I_{\min})$），且间距落入声明宽度带时，输出 `closure_state = blocked_contact_consistent`；保持段间距继续塌缩或负载跌回基线分别生成打滑/失接触假设；无外部提起/触觉传感器/结果证据时，`grasp_success` **恒为 `null`**。
2. **`TrajectoryTracking`（通用多通道轨迹跟踪诊断包）**：
   - 无需四阶段捏合标签，面向任意关节空间、平行夹爪、手腕/机械臂 SE(3) 或标量控制链路，执行逐通道跟踪误差、阶段契约核查、饱和统计、延迟增量与 DAG 偏差前沿定位，直接验证底层协议的跨本体通用性。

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

### 7.2 CLI、SDK、Foxglove 与本地 MCP Server
1. **单一原生二进制 `plectrum`**：
   - `plectrum inspect <trace> [--config run.json]`：数据体检、采集三阶段完整性、时钟与可执行判据覆盖清单；
   - `plectrum record --shm <session> --out raw.mcap`：启动 Rust 采集 Sidecar；
   - `plectrum diagnose <trace> --config run.json [--format json|md|html] [--foxglove-overlay overlay.mcap]`：单次确定性诊断，可选生成 Foxglove 派生标记 MCAP；
   - `plectrum compare <baseline> <candidate> [--fail-on regression|coverage_drop|new_hard_violation] [--junit ci.xml]`：三级回归比较与 CI 门禁；
   - `plectrum mcp`：启动轻量本地 **stdio MCP Server**（仅暴露与 `inspect / diagnose / compare` 一一对应的 3 个确定性 Tool，零状态膨胀），供 Claude Code、Cursor、Antigravity 等 Agent 直接调用；
   - `plectrum demo`：内存生成确定性多速率合成样例与故障注入演示。
2. **C ABI 与 Python SDK**：`plectrum-ffi` 导出最小不透明句柄 C 头，`plectrum-py` 构建跨平台 `abi3` Python Wheel 服务算法研究员与 Jupyter Notebook。

### 7.3 GitHub 独立 Toolkit + Agensi 专业诊断 Skill 双渠道架构
针对“**GitHub 积累开发者生态影响力 + Agensi 销售专业诊断工作流 Skill**”双渠道战略，同时严格遵守 Agensi 平台“纯文本 ZIP、无二进制、禁止强绑站外自建引流导致无本地安装即不可用”的审核边界，采用**单核双模式协同设计**：

| 维度 | GitHub 渠道（`plectrum` Open-Core Toolkit） | Agensi 渠道（`plectrum-diagnostics.zip` 商业 Skill） |
|---|---|---|
| **交付物形态** | Rust 原生 CLI/MCP 二进制、`plectrum_probe.h`、Rust 探针、Python Wheel、完整协议与基准集 | 纯文本合规 ZIP（`SKILL.md`、`references/`、`templates/`、`<20 KB` 纯标准库辅助脚本），由 `cargo xtask pack-agensi` 一键打包并经 `verify-agensi` 双环境沙箱校验 |
| **模式 A：免安装独立可用模式（保底过审与独立商业价值）** | — | **零外部二进制依赖即可工作**：对用户已有的结构化诊断报告/证据摘要执行充分性审计、缺口识别、限速契约 vs 真实故障假设排除、Foxglove 排查指引与下一项对照实验设计（脚本只做 Schema/格式校验，**绝不重写第二套数值判据引擎**） |
| **模式 B：本地引擎自动加速模式** | 提供全量多速率 MCAP 解析、URDF FK、双路径诊断与三级 A/B 计算 | 当检测到买家本地环境已安装 `plectrum` CLI（或已连接本地 `plectrum mcp`）时，自动无缝调用原生引擎直接分析原始多速率 MCAP/CSV 录制数据（脚本仅做 `--version` 探测，绝不擅自联网下载或执行安装命令，且包内不含任何站外推广引流链接） |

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

### 8.2 五阶段实施路线图（M1–M5）

| 里程碑 | 核心交付物 | 关键验收门禁（Definition of Done） |
|---|---|---|
| **M1 · 协议与双路径离线核心** | Rust Workspace 骨架、`plectrum-model`、MCAP 基础读写、v0.1 CSV/JSONL 兼容读入、双路径流式水位线内核、`inspect` 基础体检与最小 CLI | 原设计手算样例、缺口反例、时钟反例及高频瞬态毛刺场景 100% 通过；有界内存合同测试通过 |
| **M2 · 实时探针与 SHM 采集闭环** | 单文件 `plectrum_probe.h`（C11/C++17）、`plectrum-probe`、每线程 SPSC POSIX SHM、`plectrum-recorder` Sidecar、三阶段采集完整性账本 | **最高工程风险关口**：通过 C++17 写 → Rust 读跨语言互操作、满载丢弃、半写崩溃、落盘前中断回绕等 10 项压力故障注入测试（覆盖 Linux 与 macOS），实测探针热路径 P99 耗时 |
| **M3 · 运动学、契约与双任务包** | `plectrum-kinematics`（URDF + `mimic`）、4 参数单步重锚阶段契约、DAG 前沿定位、`DexterousPinch`（含 `free`/`object` 模式）与 `TrajectoryTracking` | 第二任务无需改动底层协议；通过**至少一份真实或硬件在环（HIL）多速率关节空间录制数据**端到端闭环验证 |
| **M4 · 三级回归与多端工程接口** | `plectrum-compare`（严格回放 + 分簇 Bootstrap + 覆盖率门禁）、`--fail-on` / JUnit、`plectrum-ffi` C ABI、`plectrum-py` Wheel、本地 stdio `plectrum mcp`、Foxglove 派生标记 MCAP | 45 个基准场景全绿；CLI / C ABI / Python / MCP 跨入口以及 `x86_64` / `aarch64` 跨架构输出一致性校验通过 |
| **M5 · 双渠道商业发行就绪** | Open-Core 许可证边界审查、GitHub 发行构建流水线、`integrations/agensi` 专家诊断包及 `xtask pack-agensi / verify-agensi` | Agensi Skill 在“无本地 Toolkit 纯净沙箱”与“已装本地 CLI 加速环境”双模式下均通过自动化合规与一致性验收 |
