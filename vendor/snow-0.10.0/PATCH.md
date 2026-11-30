# Snow 0.10.0 依赖修复

来源是 crates.io 的原始 `snow-0.10.0.crate`；归档 SHA-256、上游提交和未改动文件的摘要见 `upstream-source-sha256.json`。

为消除 RUSTSEC-2026-0620，将正常依赖 `curve25519-dalek` 从 4.1.3 迁移到已修复的 5.1.0；测试依赖 `x25519-dalek` 从 2 迁移到 3，避免测试图重新引入旧 Dalek。`src/`、`build.rs`、上游测试和 Noise 向量保持原字节，协议、密钥和签名格式不变。独立 workspace 只用于锁定和运行上游测试。

Snow 0.10.0 的 registry 约束仍是 `^4.1.3`；上游发布兼容的已修复版本后，应移除此路径补丁并重跑 Noise 向量、native/WASM 和身份兼容检查。此补丁不豁免任何 advisory。验证入口和实际版本、结果见修复 PR（关联 #7659）。
