# Plectrum M3-B 回放比较

```sh
plectrum compare baseline.csv candidate.jsonl \
  --baseline-config baseline.json --candidate-config candidate.json \
  --fail-on regression --out compare.json --junit ci.xml
plectrum compare before.mcap after.mcap --format md
plectrum mcp
```

CSV 和 JSONL 默认使用各自同目录的 `run.json`。MCAP 默认读取内嵌配置，也接受单独的配置文件。请比较已停止写入的文件。MCAP 先由 `analyze_mcap` 执行诊断，随后通过 `read_mcap` 对原始帧计算回放摘要。原文件 SHA-256 单独保留供审计。

## 报告与门禁

`plectrum.compare.v1` 保留两份诊断报告。两侧任务、判据、流定义、受控变量、试验和周期身份、根输入均可核对且一致时，报告使用 `strict_replay`。受控变量沿用 [v0.1 §3、§5](../../docs/references/Plectrum-v0.1-Design.md) 的 `source_id`、`initial_state_id`、`model_id`、`fixed_config_id`。额外的 provenance 字段也参与比较，仅忽略顶层 `run_id` 和 `variant`。声明来自数据提供方，工具独立核验录制的根输入。

任一条件不满足时，`descriptive_comparison` 列出 `incomparability_reasons`，不计算配对差值或新增、消除的违例。覆盖率独立检查可评价周期、目标和流样本数、匹配率、缺口、迟到、驱逐及采集完整性。多速率输出主动减少采样也会触发样本数检查，需结合采集配置复核。

严格回放按候选减基线计算差值。通过率分母为全部周期，另列共同可评价周期的通过率变化，单位均为百分点。指标使用 command，反馈保留在两侧事实中。多通道的最大误差按通道分别报告。延迟单位为 ms。`closure_final_mm` 为实际间距，`closure_final_error_mm` 为与末帧目标的绝对误差，仅在显式分段且目标可取时提供。缺失值和不可评价的差值为 null。阶段按拓扑顺序检查原始数值和相对时间，首个不同阶段不代表代码根因。

| `--fail-on` | 拦截条件 |
|---|---|
| `regression` | 单项误差、间距、波动或延迟上升，通过率下降，通过转失败，新增硬违例，覆盖率下降，或无法确认无退化 |
| `coverage_drop` | 出现覆盖率恶化 |
| `new_hard_violation` | 严格回放出现新的违例事件或失败判据 |
| `inconclusive` | 不可比，存在未定周期或指令匹配缺失 |

未指定门禁时仅生成报告。退出码 0 表示成功，1 表示运行或 I/O 错误，2 表示输入或参数错误，3 表示门禁失败。JUnit 用一个测试用例记录所选门禁，失败时附带比较详情。`--out` 和 `--junit` 均只创建新文件。

本地 MCP 使用按行 JSON-RPC，也接受以 `Content-Length` 开头的请求。用 `tools/list` 查询 `plectrum_inspect`、`plectrum_diagnose`、`plectrum_compare` 的输入格式。路径相对于服务器工作目录。工具错误和门禁失败返回 `isError: true`，门禁失败时文本仍携带完整报告。

## 实现与验收记录

沿用[会签 P0-4、S8](../../docs/reviews/v0.1-Three-Way-Peer-Review.md)和[架构基线 §6、§8.1](../../docs/Plectrum-v1.0-Architecture-Design.md)。只对无上游的阶段流计算整次运行和逐周期的 SHA-256。按 epoch、序号和流名排序，以该 epoch 首个根输入为时间原点，保留载荷类型、阶段提示、数组边界及每个 f64 的小端位模式，统一正负零。MCAP 重排受核心默认缓冲预算约束，超出重排能力时停用归因。

| 适用条件及验收目标 | 验收结果 | 证据 |
|---|---|---|
| 同源回放区分改善、退化和混合变化 | 合成样例闭合末帧误差 8.1 → 0.4 mm，保持峰峰值 2.0 → 0.1 mm。反向门禁退出 3，XML 解析通过 | [比较集成测试](../plectrum-cli/tests/compare.rs) |
| 无损身份及丢样反例 | 4e-7 差异与周期标签互换均停用归因，整体平移和正负零保持可比。删除高误差样本后两项门禁均拦截 | [载荷测试](src/input.rs)、[计数器测试](src/checks.rs)、[跨格式测试](../plectrum-cli/tests/compare.rs) |
| 本地工具调用不依赖进程重启 | 子进程逐次回复两种帧、三个工具、错误请求及后续 ping | [stdio 测试](../plectrum-cli/tests/mcp.rs) |

上述路径已实现。修改输入协议、配对规则、门禁或传输格式时，重跑对应测试和工作区检查。真机多试验统计推断留待 M4。
