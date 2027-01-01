# eventsource-stream 0.2.3 UTF-8 BOM 切片边界修复

来源是 crates.io 的原始 `eventsource-stream-0.2.3.crate`；归档 SHA-256、上游提交和未改动文件的摘要见 `upstream-source-sha256.json`，受补丁文件的摘要见 `local-patch-sha256.json`。

为从根源消除 `RUSTSEC-2026-0733`（SSE 流首块以 3 字节 UTF-8 BOM `\u{feff}` 开头时，`src/event_stream.rs` 使用 `&string[1..]` 切在多字节 UTF-8 字符内部触发 panic），将前导 BOM 剥离修正为 `&string['\u{feff}'.len_utf8()..]`，并补充单块 BOM、跨字节分块 BOM 与非首块 BOM 保留回归测试。此补丁不豁免任何 `deny.toml` advisory；待上游发布包含等价修复的新版本且 `async-openai` 升级兼容后，可移除此路径补丁。
