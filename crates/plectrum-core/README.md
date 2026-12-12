# Plectrum M1 离线诊断

在工作区根目录运行示例。CLI 默认把 JSON 写到标准输出。`--out` 只创建新文件。

```sh
cargo run -p plectrum-cli -- demo --format md
cargo run -p plectrum-cli -- inspect crates/plectrum-core/tests/data/trace.csv
cargo run -p plectrum-cli -- diagnose crates/plectrum-core/tests/data/trace.csv --format md
cargo run -p plectrum-cli -- inspect recording.mcap
cargo run -p plectrum-cli -- diagnose recording.mcap --config run.json
```

退出码 `0` 表示报告已生成，任务判定见 `summary` 和 `cycles`。`2` 表示参数、配置或数据无效，`1` 表示 I/O 或运行错误。

## 输入约定

CSV 与 JSONL 默认使用同目录的 `run.json`，可用 `--config` 指定。兼容适配器在内存中按文件顺序检查唯一性和字段，再按周期、样本和阶段排序。它把周期映射为 epoch，保留样本编号和源行号。表格的样本编号允许不连续。批量适配时的内存用量随行数增长。

原生 MCAP 的控制通道和二进制观测遵循[冻结契约 §3](../../docs/M1-M2-Wire-and-MCAP-Contract.md)。在第一条观测前写入 `run_config` 和初始 `clock_sync`，或用外部配置声明拓扑和时钟。只有通道元数据时，`inspect` 可检查原始流和健康账本，`diagnose` 需要补充配置。下面的示例用同一单调时钟记录自由捏合。阶段依赖使用上游流 ID。物理反馈使用 `role = feedback`，不设置上游阶段。

```json
{
  "run_id": "synthetic-multirate",
  "trial_id": "glitch-73ms",
  "task": "pinch",
  "streams": [
    {
      "stream_id": 1, "name": "target", "role": "stage",
      "payload_kind": "scalar_f64", "unit": "mm", "frame": "hand_base",
      "clock_domain_id": 0, "clock_domain": "monotonic"
    },
    {
      "stream_id": 2, "name": "command", "role": "stage", "upstream": [1],
      "payload_kind": "scalar_f64", "unit": "mm", "frame": "hand_base",
      "clock_domain_id": 0, "clock_domain": "monotonic",
      "window": { "lag_ns": 3000000, "epsilon_minus_ns": 0, "epsilon_plus_ns": 1, "lateness_ns": 5000000 }
    }
  ],
  "clocks": [
    { "clock_domain_id": 0, "clock_domain": "monotonic", "ref_domain": "monotonic", "offset_ns": 0, "uncertainty_ns": 0 }
  ],
  "criteria": {
    "closed_max_mm": 2, "released_min_mm": 20, "tracking_max_mm": 2,
    "hold_range_max_mm": 1, "hysteresis_mm": 0.2, "min_duration_ns": 0
  },
  "provenance": { "source_id": "synthetic" }
}
```

通用跟踪使用 `task = tracking` 和 `criteria.tracking_max`，各通道使用一致的物理单位和顺序。关节数组按已声明的 q、dq、effort 顺序展开。处理链使用 `target` 和 `command` 标识任务两端。时间换算采用源时间加偏移量，跨域比较要求参考域相同且两端不确定度之和不超过 `criteria.max_uncertainty_ns`。未配置的窗口默认零滞后、前容差 0 ns、后容差 1 ns、乱序预算 5 ms。

## 实现与验收记录

沿用[会签记录 S3、S4、S7、S11](../../docs/reviews/v0.1-Three-Way-Peer-Review.md)和[架构基线 §5](../../docs/Plectrum-v1.0-Architecture-Design.md)。M1 已实现下列路径。验收数据均来自合成输入，修改对应协议、判据或缓冲策略时运行 `cargo test --workspace` 和 `cargo clippy --workspace --all-targets -- -D warnings`。

| 适用条件与原理 | 验收结果 | 可复核证据 |
|---|---|---|
| 同源表格与原生 MCAP 优先解析显式血缘，保留各条上游路径 | 手算样例三种输入均定位到 proposal → limited。缺行退化为 (proposal, command]，独立时钟下不输出释放时间差 | [基准和反例](tests/baseline.rs) |
| 每帧检查原始信号，另以半开窗口执行目标跟踪 | 1 kHz 指令的 73 ms 毛刺触发保持失败，50 Hz 跟踪通过。迟到、乱序、三个缓冲上限和多父引用均有独立断言 | [流式测试](tests/streaming.rs) |
| 采集账本和文件完整性分开记录 | 未封尾、无法归属的丢弃、拒收帧、计数差异及闭区间缺口阻止完整性通过。容器截断单独标记并降级尾部 | [字节和账本测试](../plectrum-model/tests/protocol.rs) |

`Engine::push` 消费单条观测，`finish` 排空剩余窗口。原生流默认每流最多缓存 2 秒、8192 帧、8 MiB 的观测和索引数据，先达到的上限触发驱逐和降级。缓冲限制不包含最终报告、容器解压器和分配器开销。采样间隔中位数取最近至多 `max_samples` 个有效间隔，报告披露实际计数。极值、最大间隔和最大抖动覆盖全流。事件保留连续区段的首条证据、末样本编号及样本数。
