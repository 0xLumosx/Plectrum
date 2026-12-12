# Plectrum 回放与多试验比较

```sh
plectrum compare baseline.csv candidate.jsonl \
  --baseline-config baseline.json --candidate-config candidate.json \
  --fail-on regression --out compare.json --junit ci.xml
plectrum compare before.mcap after.mcap --format md
plectrum compare b1.mcap c1.mcap \
  --baseline-trial b2.mcap --baseline-trial b3.mcap \
  --candidate-trial c2.mcap --candidate-trial c3.mcap --min-trials 3
plectrum compare baseline.json candidate.json --format html --out comparison.html
plectrum mcp
```

CSV 和 JSONL 默认使用各自同目录的 `run.json`。MCAP 默认读取内嵌配置，也接受单独的配置文件。请比较已停止写入的文件。MCAP 先由 `analyze_mcap` 执行诊断，随后通过 `read_mcap` 对原始帧计算回放摘要。原文件 SHA-256 单独保留供审计。

## 试验清单与入口

两侧都可以直接传入 JSON 清单。相对路径按清单所在目录解析，条目中的 `config` 优先于该侧的 `--baseline-config` 或 `--candidate-config`。重复传入的轨迹也沿用对应侧的配置。每次独立试验应使用自己的 `trial_id`，同一试验拆出的多份录制应保留相同的 ID。

```json
{"trials":[{"trace":"b1.mcap","config":"b1.json"},{"trace":"b2.mcap"},{"trace":"b3.mcap"}]}
```

Rust 保留 `compare(baseline, candidate, baseline_config, candidate_config, fail_on)`，多试验入口为 `compare_trials(&[TrialInput], &[TrialInput], min_trials, fail_on)`。MCP 使用路径数组 `baseline_trial`、`candidate_trial` 和整数 `min_trials`。各入口支持 `json`、`md` 和 `html`，HTML 可离线展开查看每份录制的证据、筛选表格。单次诊断也可生成 [Foxglove 伴随 MCAP](../../integrations/foxglove/README.md)。

## 报告与门禁

`plectrum.compare.v1` 的 `baseline` 和 `candidate` 各保留第一份报告。其余录制依次保存在 `additional_baseline`、`additional_candidate`。

**Tier 1** 适用于每侧只有一份录制的情况。两侧任务、判据、流定义、受控变量、试验和周期身份、根输入均可核对且一致时，报告使用 `strict_replay`。受控变量沿用 [v0.1 §3、§5](../../docs/references/Plectrum-v0.1-Design.md) 的 `source_id`、`initial_state_id`、`model_id`、`fixed_config_id`。额外的 provenance 字段也参与比较，仅忽略顶层 `run_id` 和 `variant`。声明来自数据提供方，工具独立核验录制的根输入。

严格回放按候选减基线计算差值。通过率分母为全部周期，另列共同可评价周期的通过率变化，单位均为百分点。指标使用 command，反馈保留在两侧事实中。多通道的最大误差按通道分别报告。延迟单位为 ms。`closure_final_mm` 为实际间距，`closure_final_error_mm` 为与末帧目标的绝对误差，仅在显式分段且目标可取时提供。缺失值和不可评价的差值为 null。阶段按拓扑顺序检查原始数值和相对时间，首个不同阶段不代表代码根因。

严格回放及样本不足时保留首对录制的计数核查，包括可评周期、目标、样本数、匹配率、缺口、迟到、驱逐和采集完整性。

**Tier 2** 用于无法严格回放、但所有运行的任务、判据、接触模式、跨链路规则、模型、几何、流定义与拓扑一致的实验。每份录制都必须能按序还原根输入。`model_id`、`fixed_config_id` 必须非空且一致。允许变更运行、变体、试验、来源、初始状态、根输入及周期数，其他固定的 provenance 字段仍参与核对。

- `trial_stats` 按侧、按 `trial_id` 合并所有周期。每簇的通过率为通过数除以可评数再乘 100，误差、延迟和跨链路余量取完整可评周期的中位数。跨试验报告中位数和样本标准差（分母为 N−1）。
- 两侧 ID 集合完全相同时，按 ID 配对，取候选减基线的配对差中位数。否则取所有候选值与所有基线值交叉相减后的中位数（Hodges–Lehmann 位移）。按 ID 排序，以 SplitMix64 种子 `0x504C45435452554D` 有放回抽取试验簇 2000 次，配对时同步抽取。排序后两端各去掉 50 个估计值，其余区间为 95% CI。
- `min_trials` 默认为 3，最小为 2。任一侧独立试验数不足时，保留事实和不兼容原因，禁用归因，回归结论为 null。单项指标可用簇数或完整配对数不足时也不输出该项的位移、区间或判定。样本充足时，各项单独判定。通过率和时序余量越高越好，误差及延迟越低越好。区间包含 0 时方向未定。
- 覆盖率先在簇内合并分子与分母，再对各簇等权取平均。可评率、流匹配率下降，缺口占比（缺口数除以样本与缺口总数）、迟到或驱逐占比上升，以及任何候选录制未完成或被截断，均触发覆盖门禁。新增硬违例按阶段、代码、通道、规则去重。任一项退化、覆盖恶化或新增硬违例都会触发回归。

**Tier 3** 在受控条件不一致或不可核对时使用 `descriptive_comparison`。报告列出事实与 `incomparability_reasons`，禁用归因，回归结论为 null。

| `--fail-on` | 拦截条件 |
|---|---|
| `regression` | 严格回放单项变差或通过转失败、多试验区间显示退化、新增硬违例、覆盖率下降或结论未定 |
| `coverage_drop` | 出现覆盖率恶化 |
| `new_hard_violation` | 严格回放新增违例事件或失败判据，多试验新增硬违例类型 |
| `inconclusive` | 不可比、独立试验不足、无共同可评指标、截断或必要证据缺失 |

未指定门禁时仅生成报告。退出码 0 表示成功，1 表示运行或 I/O 错误，2 表示输入或参数错误，3 表示门禁失败。JUnit 用一个测试用例记录所选门禁，失败时附带比较详情。`--out` 和 `--junit` 均只创建新文件。

本地 MCP 使用按行 JSON-RPC，也接受以 `Content-Length` 开头的请求。用 `tools/list` 查询 `plectrum_inspect`、`plectrum_diagnose`、`plectrum_compare` 的输入格式。路径相对于服务器工作目录。工具错误和门禁失败返回 `isError: true`，门禁失败时文本仍携带完整报告。

## 实现与验收记录

沿用[会签 P0-4、S8](../../docs/reviews/v0.1-Three-Way-Peer-Review.md)和[架构基线 §6、§8.1](../../docs/Plectrum-v1.0-Architecture-Design.md)。只对无上游的阶段流计算整次运行和逐周期的 SHA-256。按 epoch、序号和流名排序，以该 epoch 首个根输入为时间原点，保留载荷类型、阶段提示、数组边界及每个 f64 的小端位模式，统一正负零。MCAP 重排受核心默认缓冲预算约束，超出重排能力时停用归因。

| 适用条件及验收目标 | 验收结果 | 证据 |
|---|---|---|
| 同源回放区分改善、退化和混合变化 | 合成样例闭合末帧误差 8.1 → 0.4 mm，保持峰峰值 2.0 → 0.1 mm。反向门禁退出 3，XML 解析通过 | [比较集成测试](../plectrum-cli/tests/compare.rs) |
| 无损身份及丢样反例 | 4e-7 差异与周期标签互换均停用归因，整体平移和正负零保持可比。删除高误差样本后两项门禁均拦截 | [载荷测试](src/input.rs)、[计数器测试](src/checks.rs)、[跨格式测试](../plectrum-cli/tests/compare.rs) |
| 本地工具调用不依赖进程重启 | 子进程逐次回复两种帧、三个工具、错误请求及后续 ping | [stdio 测试](../plectrum-cli/tests/mcp.rs) |

上述路径已实现。修改输入协议、配对规则、门禁或传输格式时，重跑对应测试和工作区检查。M3 当时将真机多试验统计推断留待 M4。

### M4-A 修订记录

在上述 M3 核验基础上，根输入或周期身份有差异但受控条件相同的录制改走 Tier 2，继续禁止单试验归因。以下验证使用合成录制，未进行真机采集。

| 方案与适用条件 | 验收目标与结果 | 证据及重试条件 |
|---|---|---|
| 按试验分簇，比较独立试验或配对台架 | 已通过。单侧 120 周期仍为 N=1，无 CI。5 对 5 样例的非配对位移为 2，配对位移为 1，区间均为 [1, 6]。重复输出字节一致 | [比较测试](../plectrum-cli/tests/compare.rs)。估计量、缺值规则或随机序列变更时复验 |
| 分簇覆盖率及新增硬违例独立门禁 | 已通过。丢样使误差中位数从 1.3 降至 0.8，两个相关门禁均退出 3。杯子样例时序余量下降 70 ms，重复违例合并为一种 | [比较测试](../plectrum-cli/tests/compare.rs)。覆盖分母、时序判据或去重规则变更时复验 |
| 伴随文件与自包含 HTML | 文件级验收已通过。原始字节不变，无压缩 Event 与 Log 可回读，拒绝覆盖。HTML 外链及注入检查通过。尚未实测 Foxglove 桌面布局 | [杯子样例](../plectrum-cli/tests/cup_knockover.rs)、[HTML 与转义](../plectrum-cli/tests/compare.rs)、[stdio](../plectrum-cli/tests/mcp.rs)。面板、schema 或渲染器变化时复验 |
