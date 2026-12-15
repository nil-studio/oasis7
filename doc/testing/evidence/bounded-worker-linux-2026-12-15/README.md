# Linux 密封 Worker 调用与资源测量（2026-12-15）

本次使用 [#9197](https://github.com/nil-studio/oasis7/pull/9197) 的 [`7c1f3f28`](https://github.com/nil-studio/oasis7/commit/7c1f3f284dccd70e760a436ec7b1e2aeed227681)。Linux x86_64、Debian 13.7、Rust 1.96.0、4 核 CPU 配额、16 GiB 内存上限。[测量原件](measurements.json) 包含两条命令、UTC 起止时间、退出码和完整输出。两条命令都以状态码 0 退出。基线测试 10 项通过，另有 9 项未被过滤器选中。本次 [#9420](https://github.com/nil-studio/oasis7/issues/9420) 仅测固定测试工件，未启用生产。

## 调用延迟

单位为毫秒。每组首次调用单列，其余 128 次用 nearest-rank 计算分位数。密封文件的创建和握手、独立编码探针均在实际调用区间之外。

| 工件 | 输入字节 | 首次 | p50 | p95 | p99 |
|---|---:|---:|---:|---:|---:|
| FixturePath | 0 | 7.441 | 7.117 | 13.281 | 16.103 |
| 密封 | 0 | 7.320 | 6.992 | 10.700 | 34.808 |
| FixturePath | 1 | 7.460 | 7.054 | 9.645 | 12.163 |
| 密封 | 1 | 7.007 | 7.808 | 12.825 | 18.171 |
| FixturePath | 256 | 9.681 | 8.331 | 14.169 | 16.429 |
| 密封 | 256 | 10.081 | 9.078 | 11.901 | 13.392 |
| FixturePath | 4096 | 9.525 | 8.778 | 12.292 | 21.905 |
| 密封 | 4096 | 8.747 | 8.907 | 13.412 | 17.074 |

## 独立诊断

每档各执行 16 次回收后单子进程资源观测、16 次进程采样、16 次传输观测和 16 次分阶段观测。RSS 为 KiB。各项诊断单独运行。

| 输入字节 | 单子进程峰值范围 | RSS 配对样本数 | 无配对的调用数 | 部分缺失的调用数 | 配对 RSS 观测最大值 |
|---:|---:|---:|---:|---:|---:|
| 0 | 11204–11588 | 63 | 0/16 | 1/16 | 15312 |
| 1 | 11172–11500 | 48 | 0/16 | 0/16 | 15288 |
| 256 | 11012–11684 | 55 | 0/16 | 0/16 | 15268 |
| 4096 | 11144–11588 | 45 | 0/16 | 0/16 | 15168 |

本机没有 procfs 的 task children 文件，独立诊断按唯一密封文件的设备号、inode 与直系父 PID 查找子进程。首次查找需遍历 procfs，后续只核对已识别的子进程。查找成本包含在采样诊断内，未进入延迟统计。没有配对读数时峰值保留为缺失。

每个分阶段样本只有一次冷编译。各阶段时间均向下取整至毫秒，0 ms 表示不足 1 ms。父进程观测区间混合了轮询、传输与子进程执行，无法单独确定 IPC 耗时。父子进程独立高水位不能相加，配对 RSS 采样可能遗漏峰值。当前结果限该测试工件及机器，整轮 Tick、生产等价性与生产门槛仍需独立验收。

## 核验方法

使用此目录的 `measurements.json`。`runs.baseline` 和 `runs.stages` 分别记录基线和分阶段测试。每条标准输出、错误输出均按原顺序保存为字符串数组，保留换行。空数组表示零字节。环境字段只保留与复测有关的项目，未附主机名、工作区路径和额外试验。

以下命令逐字节核对四份输出的长度与摘要，并从基线的原始重复样本计算分位数。结果按输入字节数和是否密封分组，单位为毫秒。

```sh
python3 - <<'PYTHON'
import hashlib, json, math, re
from pathlib import Path

runs = json.loads(Path("measurements.json").read_text())["runs"]
for run in runs.values():
    assert run["exit_code"] == 0
    for name in ("stdout", "stderr"):
        stream = run[name]
        data = "".join(stream["lines"]).encode("ascii")
        assert len(data) == stream["bytes"]
        assert hashlib.sha256(data).hexdigest() == stream["sha256"]

seen = set()
for line in runs["baseline"]["stderr"]["lines"]:
    if not line.startswith("bounded_worker_baseline_v1 "):
        continue
    fields = dict(re.findall(r"(\w+)=(\[[^\]]*\]|\S+)", line))
    key = int(fields["input_bytes"]), fields["sealed_fixture"]
    assert key not in seen
    seen.add(key)
    samples = sorted(json.loads(fields["samples_ns"]))
    assert len(samples) == 128
    print(*key, *(round(samples[math.ceil(len(samples)*q)-1] / 1e6, 3)
                  for q in (0.50, 0.95, 0.99)))
assert seen == {(n, s) for n in (0, 1, 256, 4096) for s in ("true", "false")}
PYTHON
```

## 工件摘要

* Worker SHA-256 为 `2fec090a1e4b1e545a42fdfe60ec483789d5d1b6fffdb474dd5506fdcf384b0e`。
* 分阶段样例 SHA-256 为 `e912cc29f7bce44bf7b3e3e79d97ac9235f1fc3221518b503485f92de573e71a`。
* WASM SHA-256 为 `2f400ea48a673caca6b18840320aaaa233760052a41f43d51b3bc3afc9f58dc2`。
