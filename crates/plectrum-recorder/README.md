# Plectrum M2 采集

在仓库根目录启动 Sidecar。输出路径必须尚不存在，省略 `--config run.json` 时不写配置消息。

```sh
session="/plectrum_demo_$$"
cargo run --release -p plectrum-recorder -- --shm "$session" --out "run-$$.mcap" \
  --lanes 4 --slot-count 4096 --slot-bytes 256
```

收到 `ready` 后将相同的段名传给探针。先停生产者，再向 Sidecar 发送 SIGINT 或 SIGTERM。库调用方周期调用 `Recorder::poll`，收尾调用 `finish`。正常退出会解除段名，已有映射仍可使用。SIGKILL 后由会话所有者清理该会话的段名，下一次采集使用新名字。

## 接入约定

- 在非实时阶段执行 attach、注册或查找、认领。C 的 `plectrum_probe_register` 发布描述符，再通过 `plectrum_probe_find` 获取本地游标。Rust 的 `Probe::register` 直接返回游标。并发注册遇到 `BUSY` 或 `WouldBlock` 时在管理线程重新查找或注册。
- 每个生产线程独占一条车道，每个 `(stream_id, epoch)` 只使用一个游标。一个线程可交替写多个流。重启时递增 epoch 并将序号归零。父引用超过四个时保留前四个并置溢出位。
- 未启动时附着得到禁用句柄，需在管理阶段显式重新附着。运行中 Sidecar 消失后，环满即丢弃最新尝试。释放车道后须等 Sidecar 排空才能再次认领。进程崩溃留下的 CLAIMED 车道不自动接管。
- `finalized` 表示正常封尾。校验完整性还需检查各流的 Produced、Consumed、Persisted、闭区间 `seq_gaps` 和顶层 `rejected_frames`、`unattributed_drops`。尾部归属依据车道已观测到的流和代次，协议只提供车道总丢弃数。需要独立核算每条流的尾部时应分别使用专属车道。

## M2 验收记录 · 2026-12-12

沿用[联合评审 S1、S3](../../docs/reviews/v0.1-Three-Way-Peer-Review.md)和[线协议](../../docs/M1-M2-Wire-and-MCAP-Contract.md)。每线程 SPSC 在发布前写完整槽，消费端整槽复制后释放，独立记录尝试、验收和写出。适用于 64 位小端、固定尺寸、单消费者采集。

```sh
cargo test --workspace -- --nocapture
cargo clippy --workspace --all-targets -- -D warnings
ctest --test-dir build --output-on-failure
cargo test --release -p plectrum-recorder --test capture emit_latency -- --exact --nocapture --test-threads=1
```

[自动化注入和回读断言](tests/capture.rs)在 Linux x86_64、Rust 1.100.1、GCC 13.3 通过。4 × 16,384 帧和 256 槽跨进程 50,000 帧均逐帧吻合。过载 100,064 次尝试，16 帧写出，100,048 个缺号与丢弃计数一致。异常退出无健康封尾，三种畸形槽全部拒收。测试文件标记为 `build/removable-m2-*`。

单独运行 Release 测量，每端 50,000 次成功写入预触页的空闲环，外传时间戳、8 字节标量、无父引用，包含计时开销。此次 P50 / P99 为 C++17 18 / 28 ns、Rust 15 / 22 ns。该结果仅描述本次机器与负载。变更协议、原子访问、编译器或平台时复验相应门禁。macOS 与 AArch64 实机尚未验证。
