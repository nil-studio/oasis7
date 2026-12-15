# #9420 密封 Worker 原生描述符的配对诊断

2026-12-15 18:51 UTC。Linux x86_64，CPU 4 核配额，内存上限 16 GiB，Rust 1.96.0，opt-level 3，debug_assertions=false。采用 [#9197 的测试样例](https://github.com/nil-studio/oasis7/commit/7c1f3f284dccd70e760a436ec7b1e2aeed227681)、[主线 1b3f4461d](https://github.com/nil-studio/oasis7/commit/1b3f4461d1bab488aeb0d0e0befe5384f846ba8c) 的 Executor、映像识别与原生捕获模块。复用此前 Release 库，从主线提取描述符编解码和 bounded_vec。构建材料写入主线 Cargo.lock，离线可用的 BLAKE3 实际为 1.8.8，锁定值为 1.8.9。原始归档的 helper/Cargo.lock 与 helper-deps.sha256 另存实际依赖。metadata.txt 中 #9197 旧示例和锁文件为参考，实测程序以 binaries.sha256 为准。此处为混合来源的隔离诊断，无完整正式包、签名授权或生产配置，不可用于正式发行验收。

## 观测

同一份密封程序和相同 WASM，每档 16 对，奇偶交替交换顺序。对照使用未绑定描述符的 usage-v1，实验组用当前程序实际采集的原生描述符，子进程在同一次调用前后经过 ActualNativeVerifierV1 核验。父进程预采集和独立构造校验帧在外层计时之外。共 128 次，全部输出 a0，燃料均为 8/1024。独立复核从原始记录复算八组统计。四窗合计按每次父写、子读、子写、父读的 libc 读写耗时求和。时间单位为 ms，保留三位。

| 输入 B | 请求 B 对照 / 绑定 | 父写次数 对照 / 绑定 | 四窗合计 p50 对照 / 绑定 | 外层 p50 对照 / 绑定 | 逐对外层差 p50 |
|---:|---:|---:|---:|---:|---:|
|0|377 / 7571|129 / 3773|0.084 / 1.633|7.351 / 41.852|34.506|
|1|378 / 7572|130 / 3774|0.085 / 1.684|7.602 / 42.412|34.319|
|256|635 / 7829|385 / 4029|0.212 / 1.928|7.769 / 42.683|35.188|
|4096|4475 / 11669|4225 / 7869|1.922 / 3.617|13.135 / 49.523|35.505|

本程序的 3638 B 描述符以 CBOR 无符号整数数组传输。每项分别编码，连同封套较对照增加 7194 B 和 3644 次父写。4 KiB 档子进程先读 8192 B，再读 3477 B，最后读到 EOF。所有响应均为 99 B。0 B 绑定组子写分为 16 和 83 B，1 B 对照组为 25 和 74 B，其余均一次写完。不能用固定单次写入假设推导真实计量。

外层时间包含进程启动、动态库与映像捕获、描述符编码和校验、编译、诊断管道及调度。每条读写均有计时和配对空操作，计时扰动未扣除。不能把外层差值归给校验器或净 IPC。每组 16 条的最近秩 p95 即最大值，1 B 绑定组外层最大 106.398 ms。文件设备与 inode 在程序内断言，未另存原始编号。尚无同时刻精确进程树 RSS、整轮时延或生产阈值结论。

## 从本目录复算

[逐轮数据](native-usage.json) 按输入长度、配对编号和运行次序记录。native 为 true 时启用描述符。四个读写时段及空操作合计单位为 ns，子读列表末尾的 0 表示 EOF，父读均为 9、89 和 1 字节。以下脚本检查分组与字节守恒，按表格顺序输出中位数，并输出绑定组外层 p95。

```bash
python3 - <<'PYTHON'
import json
from pathlib import Path

d = json.loads(Path("native-usage.json").read_text())
assert len(d["rows"]) == 128 and d["descriptor_bytes"] == 3638
total = 0
def ms(series, order=8):
    assert len(series) == 16
    return f"{sorted(series)[order-1] / 1e6:.3f}"
for size in (0, 1, 256, 4096):
    outer, io, lengths, writes = [], [], [], []
    for native in (False, True):
        mode = d["modes"][f"{size}/{str(native).lower()}"]
        lengths.append(mode["request_B"])
        writes.append(mode["writes"])
        assert sum(mode["child_reads"]) == lengths[-1]
        assert mode["child_reads"][-1] == 0 and sum(mode["child_writes"]) == 99
        total += 16 * (writes[-1] + len(mode["child_reads"]) + len(mode["child_writes"]) + 3)
        rows = sorted(r for r in d["rows"] if r[0] == size and r[3] is native)
        assert [r[1] for r in rows] == list(range(16))
        assert all(r[2] == (r[1] + int(not native)) % 2 and 0 < r[4] <= r[5] for r in rows)
        outer.append([r[5] for r in rows])
        io.append(ms([sum(r[6:10]) for r in rows]))
    assert lengths[1] - lengths[0] == 7194 and writes[1] - writes[0] == 3644
    paired = [b - a for a, b in zip(*outer)]
    print(size, lengths, writes, io, list(map(ms, outer)), ms(paired), ms(outer[1], 16))
assert total == 389840
PYTHON
```

[原始诊断记录](https://github.com/nil-studio/oasis7/issues/9420#issuecomment-7746208590) 对应共享工作区 `9420-native-io.tar.gz`。复查完整读写顺序、设备断言代码及每次请求的 CBOR 编码需要原始归档。解包后执行 `sha256sum -c SHA256SUMS` 和 `python3 verify.py | cmp - summary.json`。此前的[启动和传输诊断](worker-probes.md)采用另一份二进制，不能跨组相减。
