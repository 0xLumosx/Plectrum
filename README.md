# Plectrum

**机器人跨模块控制链路的分布式调用链追踪（`OpenTelemetry`）与动作回归门禁（`pytest`）**  
*Distributed Control-Pipeline Tracing & Action Regression Gate for Multi-Rate Robotic Systems*

---

## Plectrum 解决什么问题？

在遥操作与具身智能系统中，**单次画图探索交给 Python / Foxglove，单电机寄存器与硬件故障码交给厂商上位机**。Plectrum 专注解决两者之间的系统集成盲区：

1. **第一次用（5 分钟跨模块分诊定责）**：当动作没做好、灵巧手/机械臂厂商上位机却显示“电机完美跟随了 SDK 收到的指令、零报错”时，快速查清**你自己上游链路（遥操作/VLA → 重定向 → 臂手 IK → 平滑/安全限幅 → 厂商 SDK）到底哪一段先出了偏差、是模块真出 Bug 还是在按设计限幅，以及是否存在臂-手跨链路时序失步**。
2. **一直用（把线上故障焊死成防退化回归测试）**：由 **Plectrum Skill + Rust 确定性引擎** 将故障录制一键沉淀为可重复执行的回归门禁（`plectrum compare --fail-on regression`），以后每次修改算法或调参自动重跑裁决，不再为同一个跨组扯皮问题付第二次上机排障成本。

## 核心支柱（引擎 + Skill 双核）

- **一等公民 `Plectrum Skill` + 本地 `stdio MCP Server`（第一用户主入口）**：指挥 AI Coding Agent（Claude Code / Codex / Cursor / Antigravity）自动扫描业务仓库与 URDF 生成契约配置或插入探针（0 档直读旧包 → 1 档源时间戳血缘透传 → 2 档 `18 ns` SHM 探针），调用确定性引擎分诊后直接反查业务源码与 `git diff`，并固化 CI 回归用例。
- **`18 ns` 零依赖跨语言实时探针（Apache-2.0 / MIT）**：单头文件 `C11 / C++17 / C++20` 探针 [plectrum_probe.h](include/plectrum/plectrum_probe.h) 与原生 Rust 探针 `plectrum-probe`，采用每生产线程独占 SPSC 共享内存车道 + 满则丢弃最新协议，由独立 `plectrum record` Sidecar 排空落盘标准 **MCAP** 并核算 `Produced / Consumed / Persisted` 完整性账本。
- **Rust 唯一确定性核心**：双路径并行求值（逐样本高频瞬态捕获 + 跨阶段因果血缘 DAG / 有界窗口跟踪）、纯 Rust 轻量 **URDF 树正向运动学（含 `mimic` 耦合关节）**、**硬约束优先 4 参数单步重锚阶段契约**、**跨链路协同时序约束**以及无状态三级 A/B 回归比较。

## 核心文档导航

1. **最终架构与协议设计基线（Rev 2 · 引擎+Skill 双核战略聚焦版）**：[docs/Plectrum-v1.0-Architecture-Design.md](docs/Plectrum-v1.0-Architecture-Design.md)
2. **M1 & M2 二进制线协议与 MCAP 精确契约**：[docs/M1-M2-Wire-and-MCAP-Contract.md](docs/M1-M2-Wire-and-MCAP-Contract.md)
3. **产品定位三方深度复盘共识（vs Python 脚本 / vs 厂商上位机）**：[docs/reviews/Product-Positioning-Three-Way-Consensus.md](docs/reviews/Product-Positioning-Three-Way-Consensus.md)
4. **首轮三方盲评与红队会签记录**：[docs/reviews/v0.1-Three-Way-Peer-Review.md](docs/reviews/v0.1-Three-Way-Peer-Review.md)

## 里程碑进度

- **M1（已完成 ✅）**：多速率模型、MCAP/CSV/JSONL 流式读写、有界水位线双路径诊断核心与 CLI。
- **M2（已完成 ✅）**：`18 ns` C11/C++17 单头文件无锁 SPSC SHM 探针、Rust 探针、Sidecar MCAP 采集器与 10 项崩溃/满载压测闭环。
- **新 M3（已完成 ✅）**：URDF `mimic` 正向运动学与默认契约导入、硬约束优先阶段契约 + 跨链路时序约束、三档冷启动、`plectrum compare` 回放回归门禁 + 本地 `plectrum mcp` 及核心 [skills/plectrum](skills/plectrum/SKILL.md) Skill v1（全仓 77 项测试全绿）。
- **新 M4（待启动）**：真机多试验分簇统计回归、Foxglove 派生时间轴标记 MCAP、单文件交互式 HTML 报告、Python 薄绑定与 VLA 数采脏标签审计。
- **新 M5（待启动）**：跨平台发行构建与 GitHub + Agensi 双渠道打包验收。
