# Plectrum M1 & M2 二进制线协议与 MCAP 容器精确契约

本文档冻结 **M1（离线/流式诊断核心与 CLI）** 与 **M2（C11/C++17/Rust 实时 SHM 探针与 Sidecar 采集器）** 并行开发的字节级接口契约。M1 与 M2 必须严格按本文档实现，禁止各自扩展破坏二进制兼容的私有格式。

---

## 1. 字节序与平台约定
- 全部二进制结构采用 **Little-Endian（小端序）**，目标为 64 位小端平台（Linux `x86_64` / `aarch64`、macOS `aarch64`）。
- 浮点数统一为 **IEEE-754 `f64`（`double`）**。

---

## 2. SHM SPSC 共享内存段二进制布局（M2 探针 ↔ M2 Sidecar）

### 2.1 Segment Header（固定 `4096 B`，偏移 `0..4096`）
| 字节偏移 | 类型 | 字段名 | 说明 |
|---:|---|---|---|
| `0..8` | `[u8; 8]` | `magic` | 固定 `"PLCTRM01"` (`[0x50,0x4C,0x43,0x54,0x52,0x4D,0x30,0x31]`) |
| `8..10` | `u16` | `abi_major` | 固定 `1` |
| `10..12` | `u16` | `abi_minor` | 固定 `0` |
| `12..16` | `u32` | `header_bytes` | 固定 `4096` |
| `16..20` | `u32` | `lane_count` | SPSC 车道总数 $L \ge 1$ |
| `20..24` | `u32` | `slot_bytes` | 单槽总字节数（必须为 8 的倍数且 $\ge 128$，默认推荐 `256` / `512` / `1024`） |
| `24..28` | `u32` | `slot_count` | 每条车道的槽位数 $N = 2^k$（2 的幂，如 `1024` / `4096`） |
| `28..32` | `u32` | `max_streams` | 静态注册表最大流槽数（固定 `31`） |
| `32..40` | `u64` | `session_epoch` | 会话唯一代次 / 启动纳秒戳 |
| `40..48` | `u64` | `sidecar_heartbeat_ns` | Sidecar 周期原子更新心跳（普通 `u64` 存储，原子读写） |
| `48..56` | `u64` | `registered_stream_count` | 已注册 Stream 数（原子 Release 发布，最大 `31`） |
| `56..128` | `[u8; 72]` | `reserved_hdr` | 置零保留 |
| `128..4096` | `[StreamRegEntry; 31]` | `streams` | 最多 **31** 条静态 Stream 描述符（每条固定 **128 B**，`31 * 128 = 3968 B`，`128 + 3968 = 4096 B`；故 `max_streams = 31`） |

#### `StreamRegEntry`（每项固定 `128 B`，8 字节对齐）
| 字节偏移 | 类型 | 字段名 | 说明 |
|---:|---|---|---|
| `0..4` | `u32` | `stream_id` | 非零唯一标识（`1..=31`） |
| `4..6` | `u16` | `role` | `1 = Stage`, `2 = Feedback` |
| `6..8` | `u16` | `payload_kind` | 见 §3.2 `PayloadKind` |
| `8..12` | `u32` | `max_payload_len` | 最大载荷字节数（必须 $\le \text{slot\_bytes} - 96$，超限注册失败） |
| `12..16` | `u32` | `clock_domain_id` | 时钟域编号 |
| `16..48` | `[u8; 32]` | `name` | UTF-8 NUL 结尾流名 / 阶段名（如 `"target"`, `"limited"`） |
| `48..64` | `[u8; 16]` | `unit` | UTF-8 NUL 结尾单位（如 `"mm"`, `"rad"`, `"A"`） |
| `64..96` | `[u8; 32]` | `frame` | UTF-8 NUL 结尾坐标系（如 `"hand_base"`） |
| `96..128` | `[u8; 32]` | `clock_domain` | UTF-8 NUL 结尾时钟域名（如 `"host_monotonic"`） |

### 2.2 Per-Thread SPSC Lane 布局（从偏移 `4096` 起，每条 Lane 大小 = `384 + slot_count * slot_bytes`，`slot_bytes` 为 128 或 64 的倍数使每条 Lane 128 B 对齐）
| Lane 内偏移 | 大小 | 字段 | 访问所有权与原子序 |
|---:|---:|---|---|
| `0..4` | `u32` | `state` | `0 = FREE`, `1 = CLAIMED`, `2 = DRAINING`（CAS 认领，Release 释放） |
| `4..8` | `u32` | `owner_pid` | 生产者进程 PID |
| `8..12` | `u32` | `owner_tid` | 生产者线程标识 |
| `12..16` | `u32` | `generation` | 车道复用代次 |
| `16..128` | `[u8; 112]` | `pad_ctrl` | 隔离至 128 B 缓存行边界 |
| `128..136` | `u64` | `write_pos` | **Producer 独占写**（写完槽位后 `Release` store；Sidecar `Acquire` load） |
| `136..144` | `u64` | `dropped_total` | **Producer 写**（环满丢弃最新时 `Relaxed/Release` 递增） |
| `144..256` | `[u8; 112]` | `pad_prod` | 隔离至 128 B 缓存行边界 |
| `256..264` | `u64` | `read_pos` | **Sidecar 独占写**（拷出槽位后 `Release` store；Producer 按需 `Acquire` load 并本地缓存） |
| `264..268` | `u32` | `consumer_state` | `0 = IDLE`, `1 = ACTIVE` |
| `268..384` | `[u8; 116]` | `pad_cons` | 隔离至 128 B 缓存行边界 |
| `384..` | `N × slot_bytes` | `slots` | 固定长度槽位数组，槽下标 `idx = pos & (slot_count - 1)` |

### 2.3 SHM Slot Frame 布局（固定 `96 B` 元数据头 + 可变有效载荷，8 字节自然对齐）
| Slot 内偏移 | 类型 | 字段名 | 说明 |
|---:|---|---|---|
| `0..4` | `u32` | `stream_id` | 关联的注册流 ID |
| `4..8` | `u32` | `epoch` | 数据源代次（默认 `1`，重启递增） |
| `8..16` | `u64` | `seq` | **尝试写入前即递增的来源序号**（环满丢弃亦递增，留出精确空洞） |
| `16..24` | `i64` | `t_source_ns` | 来源 `CLOCK_MONOTONIC` 纳秒时间戳（$\ge 0$） |
| `24..28` | `u32` | `payload_len` | 实际有效载荷字节数（$\le \text{slot\_bytes} - 96$） |
| `28..30` | `u16` | `payload_kind` | 见 §3.2 |
| `30..31` | `u8` | `parent_count` | 内联父引用个数（`0..=4`；超过 4 置 `4` 并打 `FLAG_PARENT_OVERFLOW`） |
| `31..32` | `u8` | `flags` | bit0=`FLAG_PARENT_OVERFLOW (0x01)`, 高 4 位可选存 `phase_hint (0..=4)` |
| `32..96` | `[ParentRef; 4]` | `parents` | 每项 `16 B`：`{ parent_stream_id: u32, parent_epoch: u32, parent_seq: u64 }` |
| `96..96+payload_len` | `[u8]` | `payload` | 偏移 96 天然 8 字节对齐，直接存放 IEEE-754 `f64` 标量或数组 |

---

## 3. MCAP 标准容器契约（M2 Sidecar 写出 ↔ M1 核心读入）

### 3.1 Channel 与 Schema 映射
1. **观测数据通道**（每条 `Stream` 对应一个 MCAP Channel）：
   - `topic`: `"/plectrum/stream/<name>"`
   - `message_encoding`: `"plectrum.obs.v1"`
   - Schema: `name = "plectrum.observation.v1"`, `encoding = "plectrum.binary.v1"`
   - Channel `metadata` 必填键：
     - `"plectrum.stream_id"` (十进制字符串，如 `"1"`)
     - `"plectrum.name"` (流名称，如 `"target"`, `"limited"`, `"command"`, `"feedback"`)
     - `"plectrum.role"` (`"stage"` 或 `"feedback"`)
     - `"plectrum.payload_kind"` (`"scalar_f64"` | `"tips_xyz_mm"` | `"f64_vector"` | `"joint_state_f64"`)
     - `"plectrum.unit"` (如 `"mm"`, `"rad"`, `"A"`)
     - `"plectrum.frame"` (如 `"hand_base"`)
     - `"plectrum.clock_domain"` (如 `"host_monotonic"`)
     - `"plectrum.clock_domain_id"` (十进制字符串，如 `"0"`)
2. **系统控制与完整性通道**（`message_encoding = "json"`, Schema `encoding = "jsonschema"`）：
   - `"/plectrum/run_config"` (`schema = "plectrum.run_config.v1"`): 任务配置与 Provenance JSON；
   - `"/plectrum/clock_sync"` (`schema = "plectrum.clock_sync.v1"`): `{"clock_domain_id":0,"clock_domain":"host_monotonic","ref_domain":"host_monotonic","offset_ns":0,"uncertainty_ns":0,"t_sample_ns":0}`；
   - `"/plectrum/capture_health"` (`schema = "plectrum.capture_health.v1"`):
     ```json
     {
       "schema": "plectrum.capture_health.v1",
       "session_epoch": 1,
       "finalized": true,
       "unattributed_drops": 0,
       "rejected_frames": 0,
       "streams": [
         {
           "stream_id": 1,
           "name": "command",
           "epoch": 1,
           "produced_first_seq": 0,
           "produced_last_seq": 999,
           "produced_count": 1000,
           "probe_dropped_count": 0,
           "consumed_count": 1000,
           "persisted_count": 1000,
           "seq_gaps": [[101, 101]]
         }
       ]
     }
     ```
     *完整性判定规则*：`seq_gaps` 为闭区间二维数组 `[[first_missing, last_missing], ...]`（无缺口时为 `[]`）。若 MCAP 缺失 `finalized == true` 的 `/plectrum/capture_health` 封尾记录（例如 Sidecar 在落盘中途崩溃），或 `unattributed_drops > 0` / `rejected_frames > 0`，或 `persisted_count < produced_count`，或存在 `seq_gaps`，`plectrum inspect` 与 `diagnose` 必须如实报告 `capture_complete = false` 并将受影响窗口降级为 `inconclusive`。

### 3.2 `plectrum.obs.v1` 消息二进制载荷格式
固定 **56 字节小端头** + `parent_count × 16` 字节父引用 + `payload_len` 字节数值载荷：

| 字节偏移 | 类型 | 字段名 | 说明 |
|---:|---|---|---|
| `0..4` | `u32` | `magic_ver` | 固定 `0x504F_4201` |
| `4..8` | `u32` | `stream_id` | 数据流 ID |
| `8..12` | `u32` | `epoch` | 数据源代次 |
| `12..14` | `u16` | `flags` | bit0=`FLAG_PARENT_OVERFLOW (0x01)` |
| `14..16` | `u16` | `parent_count` | 父引用数量 |
| `16..24` | `u64` | `seq` | 64 位来源序号（弥补 MCAP `Message.sequence` 仅 `u32` 的限制） |
| `24..32` | `i64` | `t_source_ns` | 来源采样/生成纳秒时间 |
| `32..40` | `i64` | `t_emit_ns` | 阶段发布纳秒时间（未知填 `-1`） |
| `40..48` | `i64` | `t_ingest_ns` | Sidecar 接收纳秒时间（未知填 `-1`） |
| `48..50` | `u16` | `payload_kind` | `1 = ScalarF64 (8B)`, `2 = TipsXyzMm (48B, 6×f64)`, `3 = F64Vector (8N B)`, `4 = JointStateF64` |
| `50..52` | `u16` | `phase_hint` | `0 = None`, `1 = Approach`, `2 = Closure`, `3 = Hold`, `4 = Release`（可选显式阶段标签） |
| `52..56` | `u32` | `payload_len` | 载荷字节长度 |
| `56 .. 56+16P` | `[ParentRef; P]` | `parents` | 每项 16 B：`{ stream_id: u32, epoch: u32, seq: u64 }` |
| `56+16P ..` | `[u8; payload_len]` | `payload` | 小端 IEEE-754 `f64` 序列（`JointStateF64` 为 `u32 joint_count, u32 field_mask(bit0=q,bit1=dq,bit2=effort)` 后接对应 `f64` 数组） |

MCAP 标准 `Message.log_time` 填 `t_ingest_ns`（若 `-1` 则填 `t_source_ns` as `u64`），`Message.publish_time` 填 `t_emit_ns`（若 `-1` 则填 `t_source_ns` as `u64`）。
