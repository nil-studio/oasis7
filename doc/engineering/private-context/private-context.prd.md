# 私有资料管理工具产品需求

- 文档 ID：`PRD-ENGINEERING-PRIVATE-CONTEXT`
- 状态：`active`
- owner_role：`producer_system_designer`
- module：`engineering`
- last_reviewed_at：2026-12-24
- 上游：[工程域 PRD](../prd.md#PRD-ENGINEERING-035)
- 配对设计：[系统设计](private-context.design.md)
- 审读基线：`nil-studio/oasis7@68d2f503e059a7f279686f07f1d8d476b1b04f82`

## 目标与边界

开发者与开发型 AI 使用同一份机器、环境和操作说明，能够辨别内容版本、来源和检查声明。资料保存在公开源码目录之外的独立私有 Markdown 库；真实密码、Token 和签名私钥继续由 signer 或外部凭据系统管理，条目只保存凭据定位引用。公开文档与测试使用虚构资料。

工具有等价入口 `oasis7_context` 与 `oasis7_local_signer context`。资料能力不依赖 signer 安装、worker、sudo、grant、任务 ID 或业务代码 HEAD。支持 macOS 与 Linux 普通用户；首版不承诺 Windows。

产品适用性：N/A；reason=独立私有开发资料的文件、离线历史与加密恢复研发辅助工具，不定义玩家世界持久化或游戏凭据权限；scope=`crates/oasis7_context`、`crates/oasis7_secure_envelope` 与 `oasis7_local_signer context` 双入口。

## 用户行为与验收

<a id="REQ-PC-001"></a>

### REQ-PC-001 共用资料

Trace ID: O7-REQ-25e3b88f-77e1-423f-bb4b-059ef623e335

一个库对应一个 project 和一个共享范围，条目分 machine、environment、runbook。初始化、doctor、get、list、search、put、edit、archive、verify 都作用于完整单文件；默认列表与搜索排除 archived，读取仍可访问归档内容。

<a id="AC-PC-001"></a>

**AC-PC-001**（Trace refs: `O7-REQ-25e3b88f-77e1-423f-bb4b-059ef623e335`；对应 [REQ-PC-001](#REQ-PC-001)）：两 CLI 在无 signer 安装的 fixture 中输出相同业务结果与错误码；未知 context 命令不能回退 signer。中文正文、外部编辑和严格元数据错误可重复验证。

- 系统设计状态：已覆盖
- 系统设计依据：[DES-PC-001](private-context.design.md#DES-PC-001)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_context/src/model.rs`](../../../crates/oasis7_context/src/model.rs)、[`crates/oasis7_context/src/application.rs`](../../../crates/oasis7_context/src/application.rs)、[`crates/oasis7_context/tests/cli.rs`](../../../crates/oasis7_context/tests/cli.rs)、[`crates/oasis7_local_signer/tests/context_cli.rs`](../../../crates/oasis7_local_signer/tests/context_cli.rs)、[验证手册](private-context.manual.md#TEST-PC-001)
- 核对日期与基线：`2026-12-24`；基线 `nil-studio/oasis7@68d2f503e059a7f279686f07f1d8d476b1b04f82`（含 `#4580` 双入口与三类条目落地、`#10270`/`#10399`/`#10896` `context_cli` 与 L0 契约断言硬化；Hosted Linux CI `workspace-support-other` Run `50808146437` 与 `macos-15` `fleet-health` Full Run `50621503188` 通过）；环境：Hosted Linux CI、Hosted `macos-15` CI 与本地 `oasis7_context`/`oasis7_local_signer` 契约测试套件；验收范围：无 signer 安装夹具下双 CLI 业务结果与错误码等价、未知子命令零回退、三类条目单文件操作及严格 JSON front matter 校验（见 `AC-PC-001`）
- 剩余范围：无（仓库工程契约与 Linux/macOS 虚构夹具 CI 验证已闭环；开发者本机按需安装与真实私有库录入属运行期日常使用，Windows、GUI、MCP 与远程服务按首版排除范围不纳入本契约）

<a id="REQ-PC-002"></a>

### REQ-PC-002 防止覆盖

Trace ID: O7-REQ-18ede8f0-1801-4642-bab5-25827ccb3ebe

实际字节 SHA-256 是 revision；更新要求 expected revision，新建要求 if-absent。人工编辑使用私有草稿，检测冲突后保留草稿与正式内容。保存不等于提交或推送。

<a id="AC-PC-002"></a>

**AC-PC-002**（Trace refs: `O7-REQ-18ede8f0-1801-4642-bab5-25827ccb3ebe`；对应 [REQ-PC-002](#REQ-PC-002)）：同 revision 的并发更新仅一次成功；edit 期间的另一个更新不被覆盖。目录异常、容量、故障注入不能留下半个正式文件，回执准确报告应用效果。

- 系统设计状态：已覆盖
- 系统设计依据：[DES-PC-002](private-context.design.md#DES-PC-002)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_context/src/store.rs`](../../../crates/oasis7_context/src/store.rs)、[`crates/oasis7_context/src/fs.rs`](../../../crates/oasis7_context/src/fs.rs)、[`crates/oasis7_context/src/editor.rs`](../../../crates/oasis7_context/src/editor.rs)、[`crates/oasis7_context/tests/core.rs`](../../../crates/oasis7_context/tests/core.rs)、[`crates/oasis7_context/tests/cli.rs`](../../../crates/oasis7_context/tests/cli.rs)、[验证手册](private-context.manual.md#TEST-PC-002)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11180` 的 Store 初始化要求绝对路径，并拒绝悬空符号链接根目录。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#4580` 条件写与 `O_NOFOLLOW` 目录句柄防替换、`#4583` macOS 锁创建修复及 PR `#10896` `tests/core.rs` 断言强化；Hosted Linux CI Run `50808146437`、`macos-15` Full Run `50621503188` 及本地 `fs::tests`/`store::tests`/`tests/core.rs` 全绿）；环境：Hosted Linux CI、Hosted `macos-15` CI 与本地文件系统并发故障注入测试；验收范围：`sha256` revision 并发更新互斥、`edit` 冲突私有草稿保留、末端软硬链接/FIFO/越界 ID 拒绝、字节与条目双容量上限及 staging/发布故障 `effect` 回执（见 `AC-PC-002`）
- 剩余范围：无（仓库工程契约与 Linux/macOS 虚构夹具 CI 验证已闭环；开发者本机按需安装与真实私有库录入属运行期日常使用，Windows、GUI、MCP 与远程服务按首版排除范围不纳入本契约）

<a id="REQ-PC-003"></a>

### REQ-PC-003 检查声明

Trace ID: O7-REQ-7155c9e4-52c0-4fce-b440-9f008cc67a71

updated_at 是保存声明，verification 是事实检查声明。检查声明绑定业务内容摘要；正文、事实元数据、凭据引用或关系变化后失效。actor、owner、author 都是声明标签，不是认证身份。

<a id="AC-PC-003"></a>

**AC-PC-003**（Trace refs: `O7-REQ-7155c9e4-52c0-4fce-b440-9f008cc67a71`；对应 [REQ-PC-003](#REQ-PC-003)）：内容修改导致 subject mismatch；只刷新保存时间不会使事实自动变成已检查；摘要固定向量、声明年龄与声明更新语义有测试。

- 系统设计状态：已覆盖
- 系统设计依据：[DES-PC-003](private-context.design.md#DES-PC-003)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_context/src/format.rs`](../../../crates/oasis7_context/src/format.rs)、[`crates/oasis7_context/tests/core.rs`](../../../crates/oasis7_context/tests/core.rs)、[验证手册](private-context.manual.md#TEST-PC-003)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11180` 收紧根目录检查，`#11366` 在 CRLF 归一后拒绝孤立 CR，声明年龄判定未变。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#4580` 规范业务摘要与声明年龄语义落地及 PR `#10896` `tests/core.rs` 断言强化；Hosted Linux CI Run `50808146437`、`macos-15` Full Run `50621503188` 及本地 `canonical_contract_vector`/`cas_and_verification` 全绿）；环境：Hosted Linux CI、Hosted `macos-15` CI 与本地确定性向量单测；验收范围：`updated_at` 与 `verification` 分离、正文/事实元数据/凭据引用/关系变更触发 `subject mismatch`、固定摘要向量及声明过期状态判定（见 `AC-PC-003`）
- 剩余范围：无（仓库工程契约与 Linux/macOS 虚构夹具 CI 验证已闭环；开发者本机按需安装与真实私有库录入属运行期日常使用，Windows、GUI、MCP 与远程服务按首版排除范围不纳入本契约）

<a id="REQ-PC-004"></a>

### REQ-PC-004 本地历史

Trace ID: O7-REQ-67edf2d1-5b94-4cfa-b360-9f80fce01bb2

查询不触网；本地 Git 提供已提交历史，浅克隆和缺失对象明确表示不完整。历史恢复形成当前工作区新修改，要求相同 store 身份和普通条件写。

<a id="AC-PC-004"></a>

**AC-PC-004**（Trace refs: `O7-REQ-67edf2d1-5b94-4cfa-b360-9f80fce01bb2`；对应 [REQ-PC-004](#REQ-PC-004)）：恢复不 reset 或删除后续提交；replace refs 不改变指定对象含义；恶意 filter/fsmonitor 和 lazy fetch 不执行；原始字节状态与用户 porcelain 的区别明确展示。

- 系统设计状态：已覆盖
- 系统设计依据：[DES-PC-004](private-context.design.md#DES-PC-004)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_context/src/git.rs`](../../../crates/oasis7_context/src/git.rs)、[`crates/oasis7_context/src/git/identity.rs`](../../../crates/oasis7_context/src/git/identity.rs)、[`crates/oasis7_context/src/git/metadata_tests.rs`](../../../crates/oasis7_context/src/git/metadata_tests.rs)、[`crates/oasis7_context/tests/git.rs`](../../../crates/oasis7_context/tests/git.rs)、[验证手册](private-context.manual.md#TEST-PC-004)
- 核对日期与基线：`2026-12-28`；基线 `nil-studio/oasis7@49a6295aa882b34617f578e95c3f78032136e5b1`。增量复核：`#11366` 补充 LF 与 CRLF 正文编解码往返测试，历史查询路径未变。原验收基线 `2026-12-24` / `68d2f503e0`（含 `#4580` 离线原始 Git 查询、`#5444` 历史恢复契约、`#6188` CI 基础镜像固化支持 `--no-lazy-fetch`/`--no-replace-objects` 的固定路径 Git 及 PR `#10896` `tests/{core,git}.rs` 断言强化；Hosted Linux CI `workspace-support-other` Run `50808146437` 与 `macos-15` `fleet-health` Full Run `50621503188` 全量通过）；环境：Hosted Linux CI（预制离线 Git 镜像）与 Hosted `macos-15` CI；验收范围：固定路径离线 Git 能力探测、零触网与禁 filter/fsmonitor/replace-objects、`.git` 句柄防偷换、浅库/缺对象 `HISTORY_INCOMPLETE` 及同 `store_id` 条件写恢复不重置历史（见 `AC-PC-004`）
- 剩余范围：无（仓库工程契约与 Linux/macOS 虚构夹具 CI 验证已闭环；开发者本机按需安装与真实私有库录入属运行期日常使用，Windows、GUI、MCP 与远程服务按首版排除范围不纳入本契约）

<a id="REQ-PC-005"></a>

### REQ-PC-005 加密恢复

Trace ID: O7-REQ-765a6466-55ab-4947-a39d-a2e2e3a48361

当前内容可以加密导出、检查，并恢复到不存在的新目录。快照包含配置与选定条目、归档条目和引用，不包含 Git、本机配置、锁、草稿或真实凭据。

<a id="AC-PC-005"></a>

**AC-PC-005**（Trace refs: `O7-REQ-765a6466-55ab-4947-a39d-a2e2e3a48361`；对应 [REQ-PC-005](#REQ-PC-005)）：口令、kind、schema、清单、摘要、重复项和容量错误在发布前失败；已存在的目标保持原样；旧 signer 加密格式继续互操作。

- 系统设计状态：已覆盖
- 系统设计依据：[DES-PC-005](private-context.design.md#DES-PC-005)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_context/src/snapshot.rs`](../../../crates/oasis7_context/src/snapshot.rs)、[`crates/oasis7_context/src/snapshot_tests.rs`](../../../crates/oasis7_context/src/snapshot_tests.rs)、[`crates/oasis7_secure_envelope/src/lib.rs`](../../../crates/oasis7_secure_envelope/src/lib.rs)、[`crates/oasis7_context/tests/cli.rs`](../../../crates/oasis7_context/tests/cli.rs)、[验证手册](private-context.manual.md#TEST-PC-005)
- 核对日期与基线：`2026-12-24`；基线 `nil-studio/oasis7@68d2f503e059a7f279686f07f1d8d476b1b04f82`（含 `#4580` Argon2id + XChaCha20-Poly1305 独立 `kind` 加密快照、`#5444` 恢复保护及 `#10399`/`#10896` `snapshot_tests` 与 `tests/git.rs` 断言硬化；Hosted Linux CI Run `50808146437`、`macos-15` Full Run `50621503188` 及本地 `oasis7_secure_envelope` 与 `snapshot::tests` 全绿）；环境：Hosted Linux CI、Hosted `macos-15` CI 与本地加密往返/故障注入单测；验收范围：加密快照导出/检查/不存在新目录 `no-replace` 恢复、Git/锁/草稿/本机配置排除、发布前完整性阻断及旧 signer envelope 互操作（见 `AC-PC-005`）
- 剩余范围：无（仓库工程契约与 Linux/macOS 虚构夹具 CI 验证已闭环；开发者本机按需安装与真实私有库录入属运行期日常使用，Windows、GUI、MCP 与远程服务按首版排除范围不纳入本契约）

<a id="REQ-PC-006"></a>

### REQ-PC-006 有界与可维护

Trace ID: O7-REQ-24e6ff03-fbfb-4ddd-af9e-4a69abdf0c2a

读取与搜索有界，分页变化返回 stale，损坏资料不宣称完整。诊断不泄露正文或口令，TTY 控制字符安全呈现。普通项目构建和 PR 不要求私有库可用。

<a id="AC-PC-006"></a>

**AC-PC-006**（Trace refs: `O7-REQ-24e6ff03-fbfb-4ddd-af9e-4a69abdf0c2a`；对应 [REQ-PC-006](#REQ-PC-006)）：Mac/Linux 文件系统、独立 binary/caller 集成测试在既有 CI 组实际执行；稳定分页完整、页间变化被拒绝；私有数据不进入公开 fixture。

- 系统设计状态：已覆盖
- 系统设计依据：[DES-PC-006](private-context.design.md#DES-PC-006)
- 实现状态：已验证
- 实现与验证依据：[`crates/oasis7_context/src/cli.rs`](../../../crates/oasis7_context/src/cli.rs)、[`crates/oasis7_context/src/query.rs`](../../../crates/oasis7_context/src/query.rs)、[`crates/oasis7_context/src/passphrase.rs`](../../../crates/oasis7_context/src/passphrase.rs)、[`crates/oasis7_context/tests/privacy.rs`](../../../crates/oasis7_context/tests/privacy.rs)、[`crates/oasis7_context/tests/core.rs`](../../../crates/oasis7_context/tests/core.rs)、[验证手册](private-context.manual.md#TEST-PC-006)
- 核对日期与基线：`2026-12-24`；基线 `nil-studio/oasis7@68d2f503e059a7f279686f07f1d8d476b1b04f82`（含 `#4580` 有界分页与终端隐私转义、`#6939` `fleet-health` 动态双平台矩阵、`#9103` CI 元数据接线及 PR `#10896` `tests/core.rs` 断言硬化；Hosted Linux CI `workspace-support-other` Run `50808146437` 与 `macos-15` `fleet-health` Full Run `50621503188` 双平台全绿）；环境：Hosted Linux CI、Hosted `macos-15` CI 与本地 `tests/privacy.rs` / `tests/core.rs` 契约套件；验收范围：有界扫描与游标页间修改 `stale` 拒绝、损坏条目拒签完整游标、诊断零明文/口令泄露与 TTY 控制符转义、以及 Linux/macOS CI 常态化执行（见 `AC-PC-006`）
- 剩余范围：无（仓库工程契约与 Linux/macOS 虚构夹具 CI 验证已闭环；开发者本机按需安装与真实私有库录入属运行期日常使用，Windows、GUI、MCP 与远程服务按首版排除范围不纳入本契约）

## 首版排除范围

不创建或分享远端仓库，不自动提交、fetch、push、stash、merge、reset 或执行 Markdown 命令。不提供 GUI、MCP、远程服务、语义检索、附件、通用凭据库、完整多人 ACL 或条目级访问控制。标签与查询筛选不构成安全边界；不同共享范围使用不同目录、仓库与运行账号权限。

## 交付解释

源码、测试与文档具备交付条件，不代表真实机器已安装或真实私有库已录入。安装与首次使用步骤由[设计操作章节](private-context.design.md#操作与交付)承接；PR、实际 CI 与评审记录保存验证证据。
