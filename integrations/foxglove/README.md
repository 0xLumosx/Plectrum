# Foxglove 分诊

在仓库根目录运行以下命令。两个输出文件都必须使用新文件名。

```sh
plectrum diagnose benchmark/scenarios/arm_hand_cup_knockover/candidate.mcap \
  --foxglove-overlay candidate.plectrum-overlay.mcap \
  --format html --out candidate.html
```

1. 在 Foxglove 中[一并打开两个本地 MCAP](https://docs.foxglove.dev/docs/visualization/connecting/local-data)，将原始录制和伴随文件放在同一时间轴上。
2. 导入 [plectrum-triage-layout.json](plectrum-triage-layout.json)。在 [Log](https://docs.foxglove.dev/docs/visualization/panels/log) 面板选择 `/plectrum/log`，点击错误行定位。右侧 Raw Messages 面板显示 `/plectrum/events`。
3. 示例中，手臂在 250 ms 提起，手在 300 ms 闭合。检查 250 ms 的首偏点及延续至 300 ms 的时序违例。限速器的 `by_design` 信息表示合规限幅。

伴随 MCAP 不压缩。每个 [Event](https://docs.foxglove.dev/docs/sdk/schemas/event) 都有同时间的 Log。事件使用 `start_time`、`end_time`、字符串键值对数组 `metadata`，并提供 `timestamp`、`duration`。单点取 Finding 的源时间。跨链路区间从第二里程碑触发时刻起算，若提前条件尚未发生且稍后有记录，延至该记录。流级计数没有逐样本时间，统一标在首个目标时刻，`cycle_id` 为空。源时间与原始录制的采集时钟不同时，回看前需核对时钟偏移。

可直接离线打开 `candidate.html` 查看完整性账本、流契约及偏差证据。MCP 的 `plectrum_diagnose` 接受同名参数 `foxglove_overlay` 和 `format`。
