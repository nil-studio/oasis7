# Linux 密封 Worker 启动与文件读写补测（2026-12-15）

[基线报告](README.md) 和本次诊断使用 [#9197 的同一份源代码](https://github.com/nil-studio/oasis7/commit/7c1f3f284dccd70e760a436ec7b1e2aeed227681) 和相同的 WASM。两次实验分别在独立的 Release 副本插桩，各运行一次 `TMPDIR="$dst/tmp" ./bounded_worker_stages`，各采集 64 轮。两次均关闭调试断言，退出码为零，临时目录已清空。环境为 Linux 6.18.64 x86_64、Rust 1.96.0、4 核 CPU 配额、16 GiB 内存上限。

## 实测结果

单位为微秒。每档取 16 轮，按升序第 8 和第 16 个值报告 p50 和 p95。最后两列先按每轮合计四段，再取分位数。两次实验各有自己的时间线，不能跨实验配对或相加。

| 输入 B | 启动到首次读取前 p50 | p95 | 每轮请求 B | 每轮读写次数 | 读写墙钟 p50 | p95 |
|---:|---:|---:|---:|---:|---:|---:|
| 0 | 2256.400 | 3568.497 | 377 | 134 | 87.406 | 879.575 |
| 1 | 2205.799 | 8483.549 | 378 | 135 | 123.906 | 511.862 |
| 256 | 2237.461 | 3695.750 | 635 | 390 | 199.614 | 1296.385 |
| 4096 | 2565.724 | 3448.317 | 4475 | 4230 | 2251.410 | 3376.163 |

启动从父进程调用 spawn 前计至子进程即将读取请求。此时子进程还没有解码请求，档间差异不能归因于输入大小。1 B 档超过 8 ms 的样本保留在内。

读写只围绕请求和响应文件的 libc 调用取时。父进程先写请求，子进程读取请求并写响应，父进程等待结束后读取响应。两端按设备和 inode 核对文件。4096 B 档每轮有 4225 次写请求，另有两次读请求（含 EOF）、一次写响应、两次读响应。每轮响应 10 B。计时不含编码、分配、文件生命周期、启动、编译、执行和等待子进程。墙钟可能包含抢占。外层线程 CPU 时间包含内层墙钟取时开销。逐次交替的空白对照单列，未作相减。

## 归档范围

[逐轮数据](worker-probes.json) 保留两组原采集顺序、环境、插桩工件、原包与文件 SHA-256。原环境记录中的 `target/release/examples/bounded_worker_stages` 是基线样例，插桩后的实际摘要见各组 `executable_sha256`。两组分别记录共享字段和每轮不同的字段。

- `start.samples` 保留各时点的纳秒值。跨进程用 CLOCK_MONOTONIC，线程内 CPU 观测用 CLOCK_THREAD_CPUTIME_ID。
- `link.samples` 保留每轮四段汇总，段序见 `link.segments`。每段的列序见 `link.columns`，包括调用次数、请求与实返字节、实际及空白的墙钟和线程 CPU 纳秒数、空白先行次数。请求读取长度含大缓冲区和 EOF，实返字节才对应实际载荷。
- 本页可以从静态数据复算。若需检查每次调用的顺序、计时和请求长度，仍需 [#9420](https://github.com/nil-studio/oasis7/issues/9420) 记录的原始归档 `9420-worker-link.tar.gz` 中的 `calls.csv`。库内仅保留该 CSV 的 SHA-256 和逐轮分段汇总。不得由此推断无插桩的净 IPC、准确进程树峰值、整轮 Tick 或生产阈值。

## 从本目录复算

```bash
python3 - <<'PYTHON'
import json
from pathlib import Path

d = json.loads(Path("worker-probes.json").read_text())
assert d["start"]["guest_sha256"] == d["link"]["guest_sha256"]
assert d["start"]["pid_match"] and d["link"]["files_match"]
sizes = [0, 1, 256, 4096]
for name in ("start", "link"):
    run = d[name]
    assert run["sealed_test_fixture"] and not run["debug_assertions"]
    assert [(r["input_bytes"], r["index"]) for r in run["samples"]] == [
        (size, i) for size in sizes for i in range(16)
    ]

def ranks(ns):
    values = sorted(ns)
    return [f"{values[k]/1000:.3f}" for k in (7, 15)]

calls = blanks = 0
for k, (size, length) in enumerate(zip(sizes, [377, 378, 635, 4475])):
    window = slice(k * 16, (k + 1) * 16)
    starts = d["start"]["samples"][window]
    assert all(r["request_bytes"] == length for r in starts)
    launch = ranks(r["pre_read"] - r["spawn_before"] for r in starts)
    rows = [r["segments"] for r in d["link"]["samples"][window]]
    for segments in rows:
        assert [s[0] for s in segments] == [129 + size, 2, 1, 2]
        assert [s[2] for s in segments] == [length, length, 10, 10]
        calls += sum(s[0] for s in segments)
        blanks += sum(s[7] for s in segments)
    wall = ranks(sum(s[3] for s in segments) for segments in rows)
    print(size, *launch, length, 134 + size, *wall)
assert (calls, blanks) == (78224, 39106)
PYTHON
```
