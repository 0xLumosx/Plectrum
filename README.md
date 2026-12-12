# Plectrum

**面向机器人多速率数据链路的可追溯任务诊断与回归评估引擎**  
*Traceable Task Diagnostics & Regression Evaluation Engine for Multi-Rate Robotic Pipelines*

---

## 项目概览

**Plectrum** 是一套面向灵巧手遥操作与通用机器人控制链路的**低侵入实时通信采集 + 确定性离线/近线任务诊断与回归评估工具链**：

- **实时侧超薄无锁采集（Apache-2.0 / MIT 开源探针）**：提供零第三方依赖的单头文件 `C11 / C++17` 探针（`include/plectrum/plectrum_probe.h`）与原生 Rust 探针（`plectrum-probe`），采用**每生产线程独占 SPSC 共享内存车道 + 满则丢弃最新**协议，在绝不阻塞实时控制回路、不引入进程死锁的前提下，由独立 Rust Sidecar 排空落盘至行业标准 **MCAP** 容器。
- **Rust 唯一确定性核心**：原生保留多速率原始流（如 50 Hz 目标 → 200 Hz IK → 1 kHz 限幅/指令与独立物理反馈），内置**双路径并行求值**（高频逐样本毛刺捕获 + 跨阶段因果血缘 DAG / 有界时间窗跟踪）、纯 Rust 轻量 **URDF 树正向运动学（含 `mimic` 耦合关节）**、**4 参数单步重锚阶段契约**（区分限速器按设计工作与模块违例）以及**正交双维证据分级**（`value_origin` × `association_basis`，严格隔离观测事实与待验假设）。
- **无状态三级 A/B 回归门禁**：覆盖严格确定性回放、真机多试验分簇统计比较（Cluster Bootstrap by Trial + Hodges-Lehmann 位移 + 覆盖率恶化独立门禁）与描述性对照，通过 `--fail-on` 直接嵌入机器人 CI 流水线。
- **生态协同与双渠道商业交付**：支持生成 **Foxglove 兼容派生诊断标记 MCAP**、单二进制 **CLI + 本地 stdio MCP Server**、稳定 **C ABI** 与 **PyO3 Python SDK**；同时服务 **GitHub 独立开发者 Toolkit** 与 **Agensi 专业诊断工作流 Skill** 双渠道发行。

## 核心文档导航

1. **最终架构与协议设计基线（已通过定稿）**：[docs/Plectrum-v1.0-Architecture-Design.md](docs/Plectrum-v1.0-Architecture-Design.md)
2. **Gemini · Claude · Codex 三方平级盲评与终轮红队会签记录**：[docs/reviews/v0.1-Three-Way-Peer-Review.md](docs/reviews/v0.1-Three-Way-Peer-Review.md)
3. **历史 v0.1 设计文档归档参考**：[docs/references/Plectrum-v0.1-Design.md](docs/references/Plectrum-v0.1-Design.md)

## 当前状态

- **架构状态**：**架构基线已正式通过（2026-12-12）**。
- **下一步**：按 `M1 → M5` 里程碑推进洁净室工程实现，并在配置远程 Git 仓库后推送。
