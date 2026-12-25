# 本地验证、测试选择与分层手册

本分册承接[仓库级测试手册](../../../testing-manual.md)的 TCP conformance、本地检查、Cargo 反馈、选择树和 L0–L5 分层。命令和反引号中的仓库路径相对仓库根目录；原证据层级与运行判据不变。

<a id="local-selection-section-1"></a>
## TCP conformance 完成条件

Hosted fresh admission、metadata release 和 ordinary cadence 的功能验证等待原 canonical receipt、settled lease，以及有 memory intent 的双 turn 对应 memory，不把原来的三、四、八秒观察窗口当作产品 SLA。这三个用例的父进程使用 `Instant` 执行最多 60 秒的本地单调硬截止；跨进程通过 `PRE2_CONFORMANCE_COMPLETION_DEADLINE_MS` 传递 wall-clock epoch 截止，child 将剩余预算转为本地 `Instant`，nested launcher 另预留 10 秒清理。因此不能将跨进程预算描述为共享同一个纯单调时钟。父进程以 `create_new` 建立 regular log 文件，stdout 和 stderr 各保留最多 2 MiB tail，避免继承 pipe 阻塞；`PRE2_CONFORMANCE_EVIDENCE_DIR` 可保留完整日志，超时只终止自有 child。真实 pump、memory 或 terminal rejection 提前失败；metadata-held 的零提交断言、协议顺序和双 turn identity/nonce 验证仍保留。

日志仍必须满足私有性要求：测试根目录和归档目录应仅允许当前用户访问，日志应仅允许当前用户读写，并在运行前后核验权限（Unix 目录 `0700` / 文件 `0600`，其他平台须有等效 ACL）。当前这三个入口的普通 `create_dir_all` 与 log `create_new` 没有显式收窄权限，不能单凭这些 API 保证私有；是否可被其他用户读取取决于 umask、父目录与 ACL。未补齐并验证私有创建或等效环境前置时，私有性验收保持未满足，不得将功能测试通过当作权限通过；完整日志归档也须保留同等保护。本说明不代表已观察到实际泄露。

因果延迟探针只在已验证成功的 View 响应上等待，响应字节保持原样。串行运行目标用例时，可设置 `PRE2_CONFORMANCE_VIEW_DELAY_MS=600`（低于 transport timeout），分别过滤 `real_tcp_hosted_fresh_admission_observes_reserves_and_invokes_provider`、`real_tcp_fresh_admission_waits_for_successful_metadata` 和 `real_tcp_hosted_ordinary_cadence_commits_two_distinct_turns`。日志记录原请求和阶段推进；通过仍须获得同一原请求的 canonical result、唯一结算；双 turn 还须保留各自 memory。该探针验证多阶段累计延迟，不是吞吐或性能验收。

Wait Admit 与 Resume 的崩溃恢复同样等待原请求的完整提交和精确 resumed memory，真实错误仍提前失败。初次 exit73 与恢复子进程分别使用独立 phase 日志和最多 60 秒的父进程硬截止；存在外层 completion deadline 时，两阶段继承同一绝对截止并预留清理时间，不刷新预算。没有外层截止时，每阶段各自有界，不将两阶段描述为合计 60 秒。持续观察使用 `Session::drain_for` 实际读取新 TCP 帧，保留原 exchange 的 Hello/Snapshot/Ack 顺序和未完整帧，不额外请求快照；已完成的 exchange 不能代替后续读取或重复计入新快照数量。

`real_tcp_hosted_wait_admit_crash_delayed_success_preserves_completion_oracle` 保留成功 View 的 1000 毫秒响应延迟，并在恢复观察开始后，以原 request digest 与 lease 绑定一个 13 秒的真实 Wait 时钟屏障。只有同一 canonical Admit 和 Settled lease 已确认时才等待；放行前不得存在已选 wake 或 resumed model。等待期间释放 driver 锁，不阻塞 RPC；随后沿原空 tick、wake、Resume、Act 和 memory 路径完成。该专用探针沿用外层 child 截止，普通 Wait 时钟仍为原 20 秒。恢复耗时在完成循环退出时冻结，排除清理耗时；旧 12 秒观察器必须在原完成判据上失败，不能靠调整阈值、改响应字节或延长 transport timeout 通过。

Wait capture crash 恢复保留原 12 秒观察截止及精确 memory、身份和单次效果断言。失败时 `hosted_wait_capture_observation_failure` 仅输出最后 16 个截止前样本：相对毫秒、白名单 phase/operation/I/O 状态、无符号计数、逐项完成条件布尔值（原短路未求值的 memory 为 null），以及清理后的 reader/drain/worker 状态；同时报告丢弃样本数，不能将尾部样本当完整阶段历史。清理后的成功不能改变截止前判定。未知枚举记为 unknown，非数字计数记为 null；不输出 memory、模型内容、请求身份、错误正文或 checkpoint。私有完整现场仍按原私有证据合同保管，不能直接作为公开 artifact 上传。

final-budget 夹具只为已结算的原 continuation 推进 canonical 空时钟；生成 wake 后，在同一次 driver 持锁期间记录该 wake 与原请求的选择关系，避免 App 已消费 wake 后夹具继续为旧等待推进时钟。`real_tcp_hosted_final_budget_clock_rescan_preserves_resumed_reserve` 通过子进程隔离的 rendezvous，强制 App 在时钟下一轮轮询前消费原 wake 并准备第二次 Reserve；它只控制线程交错，不改写请求或提交额外世界操作。通过仍须满足原 final-budget 写失败注入、18 项状态与 5 项 Runtime ledger 回滚、原身份恢复和清理断言，不以同步 marker 代替这些结果。

Wait rejection 的初次与恢复子进程同样使用既有 60 秒上限和嵌套清理预留，分别保存 `completion-wait-rejection-initial.*.log` 与 `completion-wait-rejection-recovery.*.log`，不提高 ordinary/runtime-tests 总时限。fixture 生命周期回调先复制 root 并释放锁，再进入 gate 状态；补偿 selector 不持 gate 锁读取 root。`http_fixture::lock_order_tests` 用 channel 固定补偿锁与真实 finished/joined 回调的交错，旧锁作用域应明确失败而非挂起。`application_completion::launcher_tests` 覆盖真实初次挂起、exit73 后恢复挂起与独立日志；原 canonical、原身份、写失败及 exit73 断言仍须通过。

清理采用独立 10 秒 watchdog，必须在 worker join、node stop 完成后显式取消；超时、提前退出或无法证明全部 HTTP worker 已停止时以非零状态终止测试进程，不能丢弃活线程后释放场景 permit。`cleanup_deadline::tests` 用独立子进程注入卡死 join、锁等待、未完成清理及满 stderr 下的退出，外层仍受既有 child 监督。清理诊断是 best-effort：100 毫秒后备退出不能等待日志，输出可能为空或截断；stage/reason/exit code 的完整格式由可控 writer 回归验证，不把日志存在误作有界终止的必要条件。stream Session 的 EOF drain 使用总计 2 秒截止，不以每次读取重新计时；保留 EOF 前排队的 1 MiB 响应回归，并用持续可读 peer 验证超时后仍完成 join。这些是失败收口边界，不替代业务通过条件；宿主调度或系统调用异常仍由外层进程监督兜底。

<a id="local-check-entry"></a>
## 显式本地检查：统一入口与验收范围

普通 `git commit` 不自动执行验证，也不代表执行过检查。`./scripts/ci-tests.sh` 必须提供显式 tier，省略会报错；`commit` 是一次主动诊断，包含治理、consensus/distfs 与 Viewer contract/UI 等检查，不是自动提交门禁，也不包含 Rust fmt/完整 required。help 与本节均将其标为显式诊断。

| 当前目的 | 当前可执行入口 | 结果证明范围 |
| --- | --- | --- |
| 文档改动反馈 | `./scripts/doc-governance-check.sh` | 实际检查的结构、引用和治理规则；不证明文档语义或功能实现 |
| 最小 Rust 包反馈 | `./scripts/cargo-dev.sh check -p oasis7_proto`；测试示例 `./scripts/cargo-dev.sh test -p oasis7_proto <test-filter>` | 指定包/过滤器和开发配置；测试过滤器须核对实际非零执行，不据此声明 required/full |
| 显式本地诊断 | `./scripts/ci-tests.sh commit` | 当前 commit 清单；保留日志和未执行的 required/full 范围 |
| 正式测试 | `./scripts/ci-tests.sh required` 或 `./scripts/ci-tests.sh full` | 当前手册定义的适用 tier、实际平台和执行结果；仍需按改动补 UI/真实环境验收 |

统一入口使用 Python 3.11+；当前真实执行要求 Linux `/proc`，以便超时或取消后核实跨嵌套 session 的自有子进程已清理。选择 profile 后直接运行，不要求依次跑全部层次：

```bash
python3 scripts/check-local.py --profile quick
python3 scripts/check-local.py --profile affected --dry-run --format json
python3 scripts/check-local.py --profile affected
python3 scripts/check-local.py --profile formal --tier required
```

| Profile | 当前执行能力 | 明确边界 |
| --- | --- | --- |
| quick | 复用 `ci-tests.sh required --group baseline`；检查 committed、staged、unstaged 和非 ignored untracked 的空白问题及 baseline 已支持的工作树内容 | 不运行 Rust fmt/编译、业务测试、浏览器或服务；planner/policy 为 `not_used`。工具自测 case 与业务 case 分列 |
| affected | 从可信 base 加载同一 planner/config；将原计划交给 required driver，保留 case/target/features。支持干净提交，以及具有 snapshot 能力的可信 planner 所处理的 dirty/untracked 输入 | 已选组必须全部具备本地只读及执行证据合同，否则整次执行前 blocked，不删组后报通过 |
| formal required | 要求干净源码，显式 required，沿同一可信计划执行 canonical required 组 | 同样受当前本地组能力限制；不代替 hosted 或其他平台结果 |
| formal full | `--dry-run` 沿完整可信库存规划 | 真实执行 blocked：其余准备命令与平台组尚未完成本地适配；须补齐各组原义务，不能用 required 代替 |

当前已审计的组是 `baseline`、`codex_agent_config_validation`、`rust_baseline`、`consensus`、`distfs`、`node`、`net`、`pixel_world_bridge`、条件成立的 `oasis7_required` 和 `workspace_support`，以及 `doc_checker_contracts`、`cargo_tooling_contracts`、`compile_metrics`、`viewer_js_required`、`viewer_performance_report`。`oasis7_required` 若扩张到需要 Docker 构建 provider/builtin 资源的计划，也在启动前阻断。其余组，包括 Windows/macOS/fleet 和尚未接入结果证据的脚本组，保持 selected-but-blocked；具体原因见报告。该表是执行能力边界，不是另一套选测规则。

`workspace_support` 接受可信 version 1 的非空原生 profile 清单，仅执行未扩测的 targeted 计划；入口经 `--support-plan-file` 将完整原计划交回既有 driver，不重新选包或删除未适配项。当前 16 个可执行 profile 的写入限定于当前 worktree 的 ignored `target/` 或自有临时夹具，沿用 locked Cargo 与非零用例证据要求。工具和当前 Rust toolchain 必须预装，`oasis7_context` 另需 `/usr/bin/git` 和 `/usr/bin/python3`；不自动安装。包含 Worker/npm 准备、跨 UID 验收、尚未适配的真实 WASM target 或必要 ignored 用例的 profile，以及未知 profile、full 或扩大 features/targets 的计划，均在执行任何检查前整次 blocked，报告保留原 profile 清单和具体原因。

工程契约组三条完整 driver 清单分别有 12、10、3 项命令检查；缺少任何一项都不能通过。文档组将具有 `tomllib` 和 `markdown_it` 的同一 Python 绑定到整组及嵌套调用；过程式测试复用已有 Python contract 见证，分别核对完整入口、scenario 和实际断言，退出 0 或单独的 `OK` 文本不是完成证据。工具用例与命令检查分列，这三组的业务用例数为零。Cargo 工具组需要已有 Cargo / rustc 及 locked metadata；编译指标组还需要 x86_64 Linux、`zstdmt` 和带 `yaml/json` 的 Ruby，缺前置在整次执行前 blocked，必要 Python skip 保持 incomplete。工程 fixture 使用自己的范围和报告；编译指标的临时 worktree 登记放在自有 Git metadata 中。Linux 下既有 Windows-only fallback 不适用，可选 sccache 真缓存证明未被默认调用；报告明确保留这些未覆盖范围，不自动安装工具或用跳过代签验收。

Viewer 两组要求已准备好的 npm 依赖、Rust/WASM target、匹配锁文件版本的 wasm-bindgen CLI、agent-browser 和 Chromium；缺任何前置都在整次检查前 blocked，不安装或升级工具。源码契约、UI、生产构建、浏览器功能和认证检查沿原 driver 完整执行，产物写入本次报告下独有 Viewer 目录；浏览器只消费本次构建，现有 tracked bundle 不被改写或回退使用。UI 用 TAP-flat 核对完整正数清单，Node 用实际 TAP 计数，浏览器 suite 用完整运行的结构化回执；缺失、重复、跳过和部分结果不能通过，编排进程不重复计数。性能组保留 report-only 语义：完整采集后的阈值未达标会记录报告，采集失败仍失败，不把性能报告虚报为业务用例。浏览器配置、会话和 socket 使用隔离环境，沿已有进程监督收尾。

缺省基线只解析本地 `origin/main` 与 HEAD 的唯一 merge-base，不 fetch；`--base-ref` 必须为该信任锚的祖先。dirty 规划要求该 base 自身含 `LOCAL_INPUTS_VERSION=1`；旧 base 不支持时先 blocked，合入能力后更新本地 main 并 rebase，不能改用候选 planner。输入在私有对象目录中变成 tree，不创建 commit、操作用户 index/ref 或 checkout；base→HEAD、index、实际原始文件内容分别入图，保留抵消、删除、rename 两端和来源。显式 Cargo target/build/依赖、Rust 引用与 ignored 源码需要纳入读集或阻断。未启用 feature 可能引用尚未生成的夹具；入口记录其缺失身份，实际选中编译若需要它仍须失败，运行中出现该文件则 stale，不把缺失身份当成已验证字节。

- `--output-dir` 指定工作树外或 ignored 的报告父目录，每次创建独有子目录；不能放进 baseline 会扫描的 doc/scripts/skills 目录。省略时使用系统临时目录。text/JSON 和 `result.json` 来自同一对象，逐命令保存 argv/cwd、checker 身份、原始日志、耗时、退出码和证据数量；完成输入采集后同步附带只读 `workflow_advisory`（按重命名去重统计变更代码文件数、说明文档数、领先基线提交数及非阻断提醒，便于核对 30 文件建议、同域微改动合批与本地收敛后成批推送，不影响退出码或 `validated`）。
- `--timeout-seconds` 是每个 driver 组的时限，默认 2400 秒；`--planner-timeout-seconds` 默认 120 秒。有效检查、工具自测及业务 case 分列；无法解析的必要测试数量为 unknown/incomplete，零匹配和必要 skip 不会报通过。
- 不自动安装/升级工具，不格式化或暂存。Cargo 命令锁定依赖，保留当前 worktree target 和构建锁；外部/符号链接 target、编译器替换和未审计写入拒绝。允许 ignored 构建输出、自有临时/报告文件及锁定依赖与 advisory 缓存写入。`--offline` 禁止 Cargo 依赖联网；当前 RustSec 离线准备尚未适配，选中该组时在执行前阻断。
- 冲突、隐藏 index 标志、symlink 读集、Git 内容 filter/encoding、不支持的控制字符文件名、缺失/歧义基线和缺工具为 blocked（2）。运行中 source/index/ref/实际读集或 Cargo 配置变化为 stale_input（2）；失败、必要证据 unknown 或报告写失败为 failed/incomplete（1）；空计划为 no_checks（3）；中断为 cancelled（130）。显式 dry-run 只为 planned（0）、`validated=false`；全部必要检查实际完成才为 passed（0）。

旧 `ci-local-check-plan.py --profile affected --dry-run` 继续提供干净提交的兼容规划，始终不执行检查；其原有参数与证明范围不变。

显式格式化修改使用 `env -u RUSTC_WRAPPER cargo fmt --all`（旧包装 `scripts/fix-precommit.sh` 已随 `#7446` 移除），属于修改工作区文件的修复动作，不能当作默认只读检查。

三个 profile 的完整合同见[共享设计](../../../doc/testing/ci/ci-tiered-execution.design.md#local-check-entry-design)。未适配的 full/组/平台仍沿 #5386 承接，当前分片不关闭整体任务。按包开发 wrapper 和原显式 tier 仍可按各自原合同使用，不能把绕开统一入口的运行记作它已完成的只读验收。

<a id="local-check-entry-validation"></a>
### 本地入口核验（实施阶段）

Trace refs: O7-REQ-83ee480f-007c-446d-a05d-827c51b403e3；对应 [LOCAL-AC-1–5](../../../doc/testing/ci/ci-test-coverage.prd.md#local-check-entry-requirement)。以下核验随实际开放能力分阶段完成，结果放在实施 PR；文档设计不构成运行证据。

**每片先验证共同底线。** 核对实际命令、读取范围、允许写集合和 text/JSON 同源结果。至少一项真实有效检查通过才可报告 passed；显式 dry-run 只有 planned/`validated=false`。对照[状态表](../../../doc/testing/ci/ci-tiered-execution.design.md#local-check-entry-design)，注入本片适用的缺基线/歧义、冲突、输入不可读、缺工具、锁定依赖不可用、失败、预期测试零匹配、必要 skip、数量 unknown、空计划、取消、超时及报告写失败。未开放 profile/输入应 blocked，不能静默换范围。

核对执行前后 tracked/untracked 文件、index 与 ref；运行中改动须 stale_input。实际命令接线不得先写用户文件再回滚，取消只清理自有进程/临时目录。fake runner 用于调度与故障注入，每个开放执行 profile 还须有真实检查/消费者验证；没有业务测试的 quick 明示零业务测试，不虚构消费者覆盖。

| 交付范围 | 本阶段必要核验 | 留给后续的义务 |
| --- | --- | --- |
| quick | 真实调用 baseline，核对每项实际结果与工作树支持范围，特别检查传入 base/head 后是否遗漏 staged/unstaged/untracked；未调用 planner 明示 not_used，明确未执行 Rust fmt/编译/业务测试等类别；无法可靠处理的 dirty 输入 blocked | 不要求 Cargo 影响闭包或 dirty 精确计划，也不声称这些已覆盖 |
| affected：干净提交 | 临时仓库与现有可信 planner 同输入逐项比对；候选 policy 不能自豁免。只有 dry-run 时不得报执行通过；开放执行后用具有真实断言的小型消费者走 planner→driver→结果，核对 case/target/features 与非零执行数 | dirty 适配未完成时明确 blocked；准备性规划不算完整 affected |
| affected：dirty 精确输入 | 覆盖已提交、暂存、未暂存、未跟踪、删除/rename、特殊路径、同路径抵消、Cargo 清单/依赖变化和 ignored 显式依赖；逐项核对来源、选择理由、policy 与不可变视图，未知路径/解析不确定按可信规则扩张或阻断 | 本地选择与执行仍不代签 hosted、多平台或真实环境 |
| formal | 显式 required/full、干净 source、canonical 参数和必要组；dirty/untracked 阻断；记录实际数量、日志、缺环境与未覆盖平台 | 不依赖 dirty 精确适配，也不取消原 required/full 和真实环境验收 |

结果由入口生成，实施 PR 引用原始报告即可，不要求在 Issue、PR 和手册重复抄录同一份执行记录。每片完成后同步该片 help 与使用说明；最终按 LOCAL-AC-1–5 核对完整范围和真实证据，未完成项继续留在原任务。已有 CI 或其他正式验收只引用实际运行的版本与结果，不以本地报告替代。

<a id="local-selection-section-2"></a>
## 本地 Cargo 开发约定

普通开发任务默认将重型 Rust 编译和测试交给当前 PR 的 CI，本地优先轻量检查；以下 Cargo 命令用于按需反馈或专项验收，不是每项任务的本地必跑清单。触发条件与责任见[开发流程规范](../../../doc/engineering/workflow/source-of-truth.md#local-rust-validation)。

- 本地开发态 `cargo check/test/run/build` 优先使用 `./scripts/cargo-dev.sh <cargo-args...>`。wrapper 只调整开发 profile 与可用的 sccache，target 沿用 Cargo 原生解析，默认在当前 worktree 的 `target/`；不建立外部缓存 namespace 或符号链接，也不需要预先准备 target。直接 Cargo 与 wrapper 使用相同的 target 解析规则。
- 本地 smoke / playtest / prewarm / regression / drill / longrun 脚本若只是为了开发反馈，应 source `scripts/cargo-dev-lib.sh` 并调用 `oasis7_cargo_dev ...` / `oasis7_cargo_dev_debug_bin_dir`。`CI=1`、`CI=true` 或 `OASIS7_FORCE_RAW_CARGO=1` 跳过开发 profile，使用原始 Cargo。
- 该入口只服务开发态 profile 与编译加速，不替代本手册中的正式验收命令；手册里的 canonical 验收命令仍显式写原始 `env -u RUSTC_WRAPPER cargo ...`。
- 跨 worktree 的 registry 依赖编译结果复用由 sccache 提供，不共用 target artifacts。安装 `sccache`（macOS: `brew install sccache`）后，`cargo-dev.sh build/test/run` 自动启用它并关闭该调用的 Rust incremental；wrapper 不注入或覆盖 target 参数和环境。本地 lean 模式统一设置 dev/test debug=0，普通 dev/test profile 下 `cargo-dev.sh check/clippy ...` 启用 incremental=1 并清除 `RUSTC_WRAPPER`，以复用同一 worktree 内的增量检查状态；`build/test/run` 先选择实际缓存方式：启用 sccache 时 incremental=0，未安装或显式禁用时 incremental=1。Clippy 保留自身的 `RUSTC_WORKSPACE_WRAPPER`，不保证与 check 完整共用增量产物。显式 `--release/-r` 和非 dev/test 的 `--profile` 不使用自动 sccache，也不覆盖调用者的 profile/incremental 环境；`--` 后的参数不参与 profile 解析。sccache 执行失败直接返回错误，不切换模式重试。`OASIS7_CARGO_DEV_MODE=debug` 显式启用 debug=2、incremental=1 并关闭 sccache；不要在同一轮日常迭代反复切换模式，以免重编译。`CI=1` 或 `CI=true` 保留调用者原有的 profile/incremental 环境且不启用 sccache。`OASIS7_CARGO_SCCACHE=0` 可禁用自动 sccache，未安装时沿用 Cargo；该开关不改变本地 `check/clippy` 的增量策略。用 `sccache --show-stats` 查看命中；首次编译填充缓存，workspace/path crates 的源码路径仍进入 Rust cache key，最终链接和 proc-macro 不保证命中，`check` 不使用 sccache。
- 本地存储验收分阶段运行：先完成所需编译（可用 `env -u RUSTC_WRAPPER cargo test -p oasis7_distfs --lib --no-run --locked`），再运行 `env -u RUSTC_WRAPPER cargo test -p oasis7_distfs --lib --locked`；时限测试执行期间不要在其他 worktree 并行编译或施加资源压力。Cargo 的构建锁不保证测试运行期间独占主机资源。压力实验单独记录负载与实际截止结果，不通过延长测试 RPC 期限消除失败。依赖释放锁后立即重开的用例在独立测试进程运行，防止并行 libtest 的其他 spawn/fork 短暂继承锁描述符；子进程失败、超时和清理失败仍算失败。
- 磁盘有限时保留少量固定路径开发 worktree，串行任务在确认干净、独占且已保留未推送工作的工作区用 `git switch -c task/<task> <base>` 切换独立分支；仅并行任务新建 worktree。不要编辑 main 或主工作区。`new-task-worktree.sh --with-harness` 是完整预热的显式选项，普通后端或文档任务不需要它。
- 工作区选择先检查 `git worktree list --porcelain`，不能仅看当前聊天附件。新增使用 `./scripts/new-task-worktree.sh <module> <task> --base <ref>`；根目录由 `git config --local --get oasis7.task-worktrees-root` 指定，未配置时采用脚本默认值。复用或外部创建的工作区也直接使用本地 target，无需准备链接。入口选择规则见开发规范。
- 盘点工作区磁盘占用使用 `./scripts/worktree-gc-report.sh --footprint`，只报告 Git 与文件系统事实。固定开发 worktree 的 target 可跨串行任务保留，由负责人按容量、闲置与后续用途显式回收；一次性任务专属产物按开发规范清理。关闭 incremental 不会自动删除已有产物。回收前停止相关构建和运行进程、核对路径及资料，再执行该工作区的 `env -u RUSTC_WRAPPER cargo clean`；显式外部 target 单独核对归属，全局 Cargo 下载缓存与 sccache 不随单个工作区清空。

- 最小开发反馈示例：`./scripts/cargo-dev.sh check -p oasis7_proto`；`./scripts/cargo-dev.sh test -p oasis7_proto <test-filter>`；需要完整交互时才运行 `./scripts/worktree-harness.sh up`。正式范围仍由本手册与 CI 决定。
- `runtime-module-routing-perf-harness.sh --profile dev` 与 `build-game-launcher-bundle.sh --profile dev` 使用开发 wrapper；bundle 的读取目录与编译 target 保持一致，默认玩家 bundle 不编译 operator binaries。默认 release 性能测量、packaging 和 wasm 构建保留原入口。
- deterministic wasm / release 链路继续保持 `CARGO_TARGET_DIR` 为空；涉及 `scripts/build-wasm-module.sh`、release evidence 或 hash/receipt 对账时，不改用开发 wrapper。Docker 使用工作区内的普通 target，不额外挂载外部缓存。

<a id="local-rust-feedback"></a>
### 本地 Rust 反馈与构建复用

下表用于已经按[本地 Rust 验证分工](../../../doc/engineering/workflow/source-of-truth.md#local-rust-validation)决定执行本地检查的场景；普通任务的重型编译和测试由 PR CI 承接，不要求每次修改顺序跑完所有层次。沿用[验证与评审](../../../doc/engineering/workflow/source-of-truth.md#3-验证与评审)的局部自测和正式交付责任。

| 当前目的 | 选择的检查 | 证明范围 |
| --- | --- | --- |
| 接口、路径、泛型或生命周期修复 | `./scripts/cargo-dev.sh check -p <package>`；跨模块时包含真实消费方，测试接缝选择 `--tests` 或具名 `--test <target>` | 所选功能配置的类型检查；不执行行为断言 |
| 局部行为变化或已定位缺陷 | 对应 package/target 下能检出问题的定向回归 | 实际非零执行的用例；可复现缺陷按原规则先观察失败 |
| 模块路径已接通 | 整合负责人构建所需测试 target，再运行相关成功、拒绝与恢复用例 | 当前实际组合；各会话保留局部自测，避免重复构建同一重型组合 |
| 正式交付 | 适用的 canonical 命令、CI 与真实环境验收 | 本次交付所需范围；开发配置不代签正式结果 |

`cargo check` 跳过最终代码生成，不能覆盖所有 codegen 错误；测试名称过滤和 `--ignored` 主要改变执行范围，不保证减少所选大型测试程序的编译。`--no-run` 仅分离构建和执行。要减少构建成本，需核对 package/target/features 实际排除了哪些代码、夹具与依赖；`test_tier_required/full` 的名称不证明轻量，也不能通过关闭真实消费者需要的 feature 宣称该消费者已通过。参数语义见 [Cargo check](https://doc.rust-lang.org/cargo/commands/cargo-check.html) 与 [Cargo test](https://doc.rust-lang.org/cargo/commands/cargo-test.html)。

同一轮迭代固定适用的工具链、profile/features/flags 和 worktree target，优先重复同配置 Cargo 命令，由 Cargo 核对产物是否仍有效。一次必要构建后可运行多组相关用例；源码、依赖/lock、工具链、配置或 build-script 输入变化时重新核对构建，运行时 fixture 变化时重跑相应断言。使用 `--no-run` 后直接执行产物时，从 Cargo `compiler-artifact` JSON 获取实际 executable，保留对应 cwd、环境和动态库搜索条件；无法可靠保留时通过 Cargo 执行，不从目录猜选旧程序。复用产物不等于复用旧测试结论。

跨工作区协调重型构建，时限或性能测试期间按上述存储验收规则隔离资源压力；等待 Cargo 锁时不换 target 强制冷构建。组合检查先消除接口错误，再在可执行行为形成时运行重型测试；必要回归不能因合批而延后到交付之后。

异常构建在下一次必要运行中附带 `--timings` 和所需资源观察，区分构建总时间、执行时间、退出码及实际用例数量。Cargo JSON 可提供 target、features、profile、executable 和 `fresh`，语义见[工具输出](https://doc.rust-lang.org/cargo/reference/external-tools.html#artifact-messages)；timings 的稳定报告供人阅读，不保证精确拆出锁等待、下载、codegen 和链接的全部耗时，未知项如实保留。引用已有工具报告和日志一次即可，不为计时额外造一次冷构建或新增手工流水。当前 `cargo-dev.sh` 不自动生成这些分段报告，未采集时不宣称已有数据；是否调整编译边界依据实际瓶颈判断。

<a id="local-selection-section-3"></a>
### 旧工作区的 target 链接迁移

更新前已创建的 `target` 符号链接不会因代码更新自动消失。先用 `ls -ld target` 与 `readlink target` 核对目标，停止相关构建/运行并确认没有其他使用者。对已确认指向旧集中 Cargo 缓存的链接，使用 `unlink target` 只移除链接；后续 Cargo 自动创建普通 `target/`。已有普通目录无需迁移，不要对目录执行此命令。旧链接的外部产物在确认可重建、归属和无进程/其他工作区引用后单独删除；不能递归清空 `.oasis7-cache`、全局 Cargo 或 sccache 目录。脚本不自动改写或删除未知目标。

<a id="local-selection-section-4"></a>
### ECS 缓存与完整 native 构建测量

ECS workspace 缓存的容量、信任边界和证据标准见[CI 设计](../../../doc/testing/ci/ci-tiered-execution.design.md#ecs-workspace-artifact-cache)。`ecs-packages.yml` 先做只读容量预检，构建后重新清点；缓存故障继续完整构建。核对 `ecs-native-timings` 中的 preflight、stage、restore、save 及 unit 报告：配置预算不等于实时额度，action 命中不等于 payload 验证通过，`stage.save=true` 不等于远端已保存。两代为保留目标；容量足够时先保存第三代，再由独立维护确认当前条目并回收未保护旧代。容量不足应报告跳过，不能先删恢复点腾空间或提高额度。精确命中的成功 producer 也重新确认条目并触发维护。

完整 ECS 包由 `ECS Server Package`（`ecs-packages.yml`，产出 `oasis7-ecs-linux-x64`）构建，用于验证 Web/native 组合与 package source/hash。真实跨 run 加速仍需可信 main producer 保存成功和独立 consumer 恢复后的实际编译/包身份，PR 分支始终只读（原一次性对照入口 `ecs-build-metrics.yml` / `scripts/ci-ecs-build-metrics.py` 已按 `#8043` 退役下线）。

<a id="testing-default-selection-tree"></a>

## 默认测试选择树（影响面覆盖 + 最小充分测试）

先按改动影响面选择最小测试集，再按风险升级；不要把 `required`、`full` 或 release gate 当作“无脑全跑”的替代品。每次结论至少写清：本次影响面、已跑最小测试集、证据路径、未覆盖/残余风险。

CI 分层口径：ordinary PR 以 impact-scoped `required-gate` 作为 premerge 最小 blocking set，缺陷拦截优先、速度优化其次；`full` 只因 release、高风险、历史缺陷升级、信号触发或 schedule 运行。任何被选择的性能 surface 都必须采集环境、原始复现与样本；稳定可复现的环境特定采样阈值及有时限 waiver 生命周期成熟前，结论仅为 report/watch。

1. 文档、治理、脚本元数据：默认 S0；docs-only 同时执行命中的 contract / planner 样例。若改动测试/发布口径，再追加对应脚本的 syntax/dry-run 或 planner 样例，不因文档改动直接升级到 full。
2. runtime / simulator / world-model：定向 S3 回归和 CI 选中的必要 Rust 组；按跨模块、持久化与确定性影响扩大。
   - runtime timing、`RuntimePerfSnapshot`、LLM latency split、health/bottleneck 或 report consumer 变更，先读 `doc/testing/performance/performance-coverage-gap-matrix-2026-06-09.md` 的 Runtime/LLM 行；`llm-longrun-stress.sh` 输出属于 S8 诊断/长跑证据，不是默认 PR latency gate。
3. Viewer / Web / 可见 UI：触达 `crates/oasis7_viewer/**` 时先跑 JS-required deterministic contract / component test；触达可见表面时追加 S6 JS-browser 截图与模型视觉评审。只有触达 `crates/pixel_world_bridge/**` 或真实 bridge Rust/wasm 构建依赖时，才把 S5 作为 scoped required。
4. node / net / consensus / distfs：对应 S4 子系统与消费者；在线协议、复制、恢复、finality 或编排语义相关时加 S9/S10。这些可以是普通 CI 的本地多进程测试；只有具体环境缺口才追加专项集成。
5. CI 控制：运行真实 Git fixture、候选执行入口、job 图与失败传播回归，再执行当前 HEAD 的普通 PR CI，遵守可信 BASE 计划选择的组。
6. builtin wasm / module release / hash：先跑对应 scope planner 与 module-set evidence；发布或跨 runner claim 才进入 release evidence 对账。
7. playability / player continue claim：自动化只能证明“没坏/可回归”；`L4A`、`L4B`、`L5` 按 claim 强度升级，不得互相替代。
8. release candidate：默认完整 release gate；任何 `--skip-*` 都必须写明原因，并在 summary 里保留 claim boundary。带 skip 的结果只能支撑剩余已执行步骤，不能支撑被跳过层级的 release claim。

<a id="pr-slice-verification-mapping"></a>
### PR 切片分级验证映射（Slice-Type 对齐）

配合[暗发布切片、契约锁边界与熔断规范](../../../doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)与 `./scripts/check-pr-boundaries.sh`，按切片类型选择匹配的本地验证粒度，避免空壳契约建单或未接线的暗代码单无谓拉起全套重型运行栈：

- **Zero-Diff Contract Draft PR（空壳契约态）：** 仅由 `./scripts/check-pr-boundaries.sh` / `.github/workflows/pr-boundary-gate.yml` 校验 `Slice-Type` 与 `Allowed-Crates` 边界元数据契约，自动跳过重型编译与测试。
- **`[Slice: Dark]`：** 必须跑通 `./scripts/check-pr-boundaries.sh`、受影响 Crate 的 `./scripts/cargo-dev.sh check`（正式验收用 `env -u RUSTC_WRAPPER cargo check`）与新增模块单元测试，以及 CI 选中的 `required-gate` 最小集；未挂载活跃入口时无需启动完整本地 Viewer / LLM 栈。
- **`[Slice: Adapter]`：** 必须跑通 `./scripts/check-pr-boundaries.sh`、投影/服务/客户端 API 契约转换测试与相关 Fixture 回归。
- **`[Slice: Cutover]`：** 必须跑通 `./scripts/check-pr-boundaries.sh`，并按实际接线功能影响面执行完整的运行时状态机回归、持久化测试、Viewer/浏览器闭环（S6）或端到端链路验证，同步清理仅保护已退役旧兼容分支的临时测试；命中 Agent 游戏功能时按开发规范 §3.1 执行独立实玩自测。
- **`[Slice: Bugfix]` / `[Slice: Docs]` / `[Slice: Chore]`：** 先通过 `./scripts/check-pr-boundaries.sh`，再按上方触发矩阵执行对应缺陷回归、文档治理检查（`./scripts/doc-governance-check.sh`）或脚本/CI 契约测试。

<a id="regression-oracle"></a>
### 回归用例：公共行为与独立预期值

用例先写清触发输入/状态、真实观察点和合同预期，再选择能稳定检出缺陷的最小接缝。优先经受影响的公共入口走到消费者结果，而不是对私有函数调用次数或内部对象形状做镜像断言；一次只覆盖一个清楚行为，先观察因原症状失败，再修复并验证受影响边界。

- 预期值来自适用合同中的明确样例、独立手算或可核对的权威原件。不要调用被测 decoder、projection 或关联函数生成 expected，再与自身比较。
- 最小纵向闭环要经过本次真正要验证的接线、状态持久化或授权边界。mock 可以隔离不可控外部依赖，但不能替代正在验证的边界；只有 fixture/mock 的结果不宣称真实服务、网络或 Runtime 已通过。
- 按受影响行为复用或补充能区分正确与错误实现的正/负例。例如 cognition committed、业务 receipt rejected 时，断言候选已提交与业务已拒绝、未成功分别成立；仅断言 HTTP 200 或 committed 应不足以判成功。对原 world/request/适用 fence 做不匹配变体，核对相关校验拒绝及合同规定的无副作用结果。
- 行为稳定时，不让测试绑定无关内部拆分；重构后应继续由同一公共行为断言保护。已有用例能检出缺陷就复用，不为方法补一套同义测试。
- <a id="test-value-and-retirement"></a>**测试有效性与退役边界：** 新增或保留的测试须断言具体状态转移、业务不变量或错误类别，避免无断言空跑、孤立 `.is_ok()` / `.is_some()` 表面断言，以及违反证据分层将直接改内存的夹具标称 `L4B / self_playtest`。评审与清理时区分两类序列化测试：`oasis7_proto`、`oasis7_viewer_codec` 及冷归档等跨进程/跨版本线协议向后兼容往返测试属于必要的兼容合同保护；未自定义实现的纯内存 `Clone` / `Debug` 编译器样板测试无需重复堆砌。安全边界、共识、跨会话恢复与历史事故回归不得仅凭低频触发删除；定向变异（如 `cargo-mutants`）与慢测消融作为只读诊断参考，不设全仓变异分数硬门槛。

<a id="shared-interface-conformance"></a>
### 接口共用契约验证：ModelProvider 首个试点

Trace refs: O7-REQ-f1388c2b-6f64-4ebd-886e-0b741bfe176c

本节落实[接口前置交付](../../../doc/engineering/workflow/source-of-truth.md#interface-prerequisite-delivery)的验证方法。试点选用现有 `oasis7_agent_api::ModelProvider` 的 `CallerSnapshot` 模式；接口、DTO 和依赖权威仍为 [GameClient / Harness 设计](../../../doc/world-simulator/llm/agent-game-client-boundary.design.md#des-agc-001)。`ProviderConversation` 的会话历史、工具结果顺序和恢复由其原设计及专门测试负责，不因这一试点取得覆盖。

**当前能力与待实施增量。** `crates/oasis7_agent_api/src/model_provider.rs` 已唯一声明 trait、请求/响应、错误及 `complete_checked`；Harness 的 `native_task_tests.rs` 已有本地 `FakeProvider`；`crates/oasis7_model_provider/tests/transport.rs` 已通过本地 HTTP/SSE 夹具驱动真实 `OpenAiChatCompletionClient`，验证工具名、参数、使用量和请求线格式。它们目前没有共用同一套可复用行为断言，也没有 API crate 的 `test-support` feature；下述共享支撑和接入属于待实施方案，不是现成命令或已通过结果。

**支撑代码与单一写入者。** 前置实现复用现有 trait，不另造 port 或镜像 DTO。在 `oasis7_agent_api` 内增加显式启用的 `test-support` 模块，提供脚本化 fake、场景数据和公共断言；仅测试的 dev-dependency 启用，检查正常/build 依赖闭包不因此引入 Harness、真实 provider 或 Runtime。API 共享写入者统一修改其 `Cargo.toml`、模块导出和支撑代码；适配器执行者只负责 `oasis7_model_provider/tests/` 的真实构造器与 HTTP 探针；消费执行者负责 Harness 的测试接入。任务负责人把这些范围分配给唯一现任执行者并承担组合验收，可以兼任，沿用现有 Issue/PR 的交接记录。

fake 的控制面限于本例所需的每次响应/错误队列及收到的完整请求快照；每例重新构造，脚本耗尽显式失败，不自动返回成功或吞掉错误。共用断言接受实现构造器与观察探针，以相同请求和独立预期值经 `ModelProvider::complete_checked` 调用；fake 探针记录 `complete` 输入，真实适配器探针读取本地服务收到的请求。两种构造器的编码不同可以接受，但公共响应及错误判据不能复制成两份。最小消费者复用 Harness 已有的 `NativeTaskRunner` 用例，依赖同一 API 类型和 fake；生产代码的世界授权与提交路径不由测试支撑接管。

| 共用场景 | 输入/观察点 | 两种实现共用的判据 |
| --- | --- | --- |
| 合法单次工具返回 | 固定合法 digest、`quote_factory` schema；脚本返回参数 `{"factory":"f1"}` 与 total tokens `5` | 返回相同 request digest、精确工具名/参数及 usage；观察输入保持所选 prompt/tool 内容。`provider_id`、时延等实现特有信息不要求相等 |
| 请求在调用前拒绝 | 非规范 digest；另选空 model 与空 tool name；记录 fake 调用和本地 HTTP 请求数 | 分别返回 `invalid_request_digest`、`invalid_model`、`invalid_tool_schema`，`retryable=false`，且实际 provider 调用数为零。只证明模型调用未发生，不外推世界副作用 |
| 供应商暂不可用 | fake 返回 `provider_unavailable`；真实适配器收到本地 HTTP 503，使用已有 native 单次预算配置 | 保持 `provider_unavailable` 与 `retryable=true`；不把错误变成成功或假定该标志已授权额外物理调用。真实请求次数仍由适配器预算用例验证 |
| 错配/空响应防线 | 测试专用包装器在 `complete` 后、`complete_checked` 校验前替换 digest 或清空 turns，分别包裹两种实现 | 分别拒绝为 `response_identity_mismatch` 或 `empty_model_response`，且 `retryable=false`。这是公共校验防线测试；真实适配器当前从请求复制 digest，HTTP 夹具不能独立制造该错配 |

`complete_checked` 当前只做请求校验、`complete` 和响应校验，不会自动调用 `preflight`、`check_execution`，也不会校验所有预算或工具权限。非法 caller schema、未声明工具返回、native 零预算、物理重试和重定向继续由真实适配器既有测试负责；不得把这些实现专属规则误写成全部 `ModelProvider` 的默认行为。`ModelProviderError.code` 仍是现有可扩展字符串合同，本试点只断言所选稳定代码与 `retryable`，不新增全局错误枚举迁移。

**防止测试自证。** 前置 PR 中先在 fake 上运行合法场景并通过，再用测试专用包装器把返回参数 `factory` 改成另一个合法字符串，重新运行同一合法场景断言，要求失败；后继 PR 接入真实适配器后，也在真实适配器上运行合法场景及同一破坏性反例，并在实际组合上验收；不要为被破坏实现另写一个期待失败的替代业务断言。实现时可用捕获断言失败的定向测试保留此证据，或在临时变体运行后撤销破坏，不能提交永久失败的普通测试。此反例应证明原公共断言能区分行为偏差，不能只证明测试进程启动过。

**小 PR 与组合验收。** 第一个前置 PR 交付共享支撑、fake 通过及上述反例、一个实际 Harness 消费用例；API 已存在，生产行为无需等待未来实现才成立。其固定提交可供真实适配器接入 PR 消费，合入后核对实际 merge 版本；共用代码继续由同一写入者维护。后继 PR 把同一场景接到本地 HTTP 的真实适配器，并由整体负责人在实际组合上执行两种实现与最小消费者回归。若共享支撑与首次接入无法独立正确，可合成一个小而完整 PR，不机械拆分。文档交付后仍保留实现、真实接入及最终组合验收清单。

以下是已有测试入口，用于实施前盘点及实施后的受影响回归；新增共用场景落在哪个测试目标，由实现 PR 写明实际命令与受测版本：

```bash
env -u RUSTC_WRAPPER cargo test -p oasis7_agent_api model_provider::tests
env -u RUSTC_WRAPPER cargo test -p oasis7_model_provider --test transport --test physical_budget
env -u RUSTC_WRAPPER cargo test -p oasis7_agent_harness native_task::tests
```

本地 HTTP 通过只证明生产适配器在受控传输中的映射行为；不需要外部模型密钥，也不证明供应商可用性、真实认证、费用、持久化、Stop/撤权或 Runtime 提交正确。重复调用在此接口上不承诺去重；请求身份不等于 exactly-once。需要上述能力的任务沿原设计补充真实边界验收，不因 fake、共用断言或文档合入而关闭。

<a id="request-recovery-regression"></a>
### 原请求与恢复路径的定向回归

只选择本次修改涉及的场景，并先确认当前实现与适用合同。API 身份、幂等作用域、错误码及保留边界以 [Game API 设计](../../../doc/world-simulator/llm/external-agent-game-api.design.md)和[外部 Runtime 验证手册](../../../doc/testing/manual/external-agent-runtime-contract-validation.manual.md)为准；下表是用例选型，不新增接口、统一 TTL、数据库方案或 exactly-once 承诺。尚未实现的路径保持 planned/未覆盖。

| 受影响场景 | 输入或故障位置 | 观察与判据 |
| --- | --- | --- |
| 同意图重复 / 并发 | 在合同允许重投的入口，保留完整原身份与原 payload 重投或并发到达 | 返回原结果或明确未决，权威业务效果不重复；不能只数响应次数 |
| 同标识异内容 | 在合同定义的同身份范围改变 payload；另保留不同合法意图作正例 | 冲突/拒绝而非误回另一意图的成功；合法不同意图不被误合并 |
| 效果后、响应前断连或崩溃 | 原请求已发出，调用方缺最终响应，再恢复 | 先查原请求；仅在该合同已确认允许安全重投时保留原签名/nonce/payload/correlation 重投，否则只回查并报告阻塞；不换 ID、world 或 Context 绕过未决 |
| pending / unknown / 存储暂不可读 | 返回未决、无法读回或原证据不足 | 保持未确认并遵循该合同的新写限制；不把无响应/读取失败当业务失败，不制造竞争写 |
| 到期、Stop 或撤权 | 分别尝试原结果回读与新副作用 | 读取仍检查当前读授权；旧 grant/fence 不因恢复复活，新写按当前合同拒绝或停止 |
| recent window / 历史保留边界 | 结果退出近期窗口，或原历史材料不可得 | 窗口缺项不证明失败；沿支持路径查原结果或当前资源，区分 HistoryUnavailable 与 Unknown，不用新请求填补失去的历史 |

恢复验证应分别回答“旧请求有没有重复”“原结果能否读回”“恢复后能否继续服务”。若本次结论包含恢复后可服务，按适用的 [V-RECOVERY / J1、J2 正向继续要求](../../../doc/testing/prd.md#qa-infrastructure-scene-families)选择实际层级：在原未决已按合同处理、当前 authority/fence/权限/资源及预算允许后执行获准的新意图，核对权威效果与后续推进；不能用只读恢复、root 相等或效果至多一次代替正向结果。不相关的接口/UI 修改不因此扩成完整基础设施恢复验收。

判定记录沿用实际 PR/Task 与所选套件的原证据，标清执行/未执行和环境边界。故障注入只在授权隔离环境进行；固定 fixture 验证不代签真实 Runtime、浏览器或部署恢复。

<a id="local-selection-section-5"></a>
### Rust required 范围预览

```bash
(
  set -e
  git fetch origin main
  scope_base="$(git rev-parse --verify 'origin/main^{commit}')"
  python3 scripts/check-local.py --profile affected --dry-run --base-ref "$scope_base" --format json
)
```

`--dry-run` 从可信基线提取 `ci/policy.toml`、`scripts/governance` 与冻结发布包 `third_party/oasis7-ci`，经 `scripts/governance/ci_launcher/oasis7_ci_launcher.py` 解析原生 `oasis7-ci plan` 计算受影响集合（`validated=false`，不表示测试已经执行）；仅针对干净已提交 `HEAD` 做兼容预览时也可调用 `python3 scripts/ci-local-check-plan.py --profile affected --dry-run --base-ref "$scope_base" --format json`。计划输出 `groups`、`resources`、`reasons` 与 `scope`（`targeted` 或 `full`）；`full` 是 ordinary required 组全选。CI 从事件 BASE 同步加载 `oasis7-ci`、`scripts/ci-required-scope.json` 与 `oasis7-ci verify-gate`，结合 source 与实际测试合并树物化 `selection.json`；候选 checkout 的 `scripts/ci-tests.sh` 执行真实测试。普通组为原生 job，fleet-health 按平台子契约矩阵调度；最终 `required-gate` 由 BASE `oasis7-ci verify-gate` 校验同一次 run 的原生 needs。路径选择与迁移由 `tools/oasis7-ci/tests/` 契约回归与 Git fixture 验证。

同一 PR 的后续运行会替代同组已有运行；仅重跑当前 HEAD，旧 HEAD 重跑也会竞争。不同 PR 和非 PR run 独立。

<a id="testing-layer-model"></a>
## 分层模型（针对当前仓库）

<a id="local-selection-section-6"></a>
### L0 静态与工件一致性层
- 目标：尽早拦截格式漂移、内置 wasm 工件漂移与基础脚本/文档契约问题；不承担目标特定编译。
- 性质：最快、最确定。

<a id="local-selection-section-7"></a>
### L1 核心逻辑确定性层（oasis7 主体）
- 目标：覆盖 runtime/simulator/world-model/LLM 行为/viewer 协议主逻辑。
- 入口：`test_tier_required` 与 `test_tier_full`（主要分布在 `oasis7_runtime`、`oasis7_world_state`、`oasis7_world_state_records`、`oasis7_simulator` 与 `oasis7_runtime_host` 等核心逻辑包；历史 `oasis7` 伞包已退役）。
- 性质：主覆盖层，应承接绝大多数回归风险。

<a id="local-selection-section-8"></a>
### L2 协议与联机集成层
- 目标：验证 viewer live、web bridge、离线回放链路、wasmtime 路径等跨模块协作。
- 性质：比 L1 慢，但比 UI 端到端稳定。

<a id="local-selection-section-9"></a>
### L3 分布式子系统层（node/net/consensus/distfs）
- 目标：验证共识、网络、复制、存储一致性与恢复链路。
- 性质：不应缺席；否则“整应用测试”会有明显盲区。

<a id="local-selection-section-10"></a>
### L4A synthetic 内部闭环层（Web 为默认）
- 目标：验证 formal player surface 的真实可用性（加载、交互、状态可见、无 console error），并在此基础上完成 synthetic internal playability review。
- 默认：agent / QA 在当前 git worktree 内做开发回归时，优先使用 `./scripts/worktree-harness.sh up` 起一套 worktree 隔离 Web 栈；它会为当前 worktree 派生独立端口组、bundle / runtime / artifact 根目录与浏览器 session，并把状态写到 `output/harness/<worktree_id>/state.json`。这一层属于 `L4A synthetic`，可以产出 UI 闭环、subagent review、persona panel 等内部模拟证据。`scripts/run-launcher-stack.sh` 保留为底层 bootstrap，并支持 `--bundle-dir <bundle>` 复用产物入口；当 bundle 缺少 freshness manifest 或已落后于当前工作区源码时，脚本会默认阻断。launcher stack 与 `--with-harness` 预热都走 formal gameplay 的 active LLM path；`--no-llm` 只保留给连接已认证 World Service 的直接 `oasis7_service_gateway connect --no-llm` 观战/调试排障。
- 完整 `L4` scaffold：`./scripts/prepare-playability-l4-review.sh` 只准备当前 worktree 自己的 `output/harness/<worktree_id>/artifacts/playability-l4-<timestamp>/`，包含 `l4-review-packet.md`、`role-review-cards/*.md`、`persona-cards/*.md`、`l4-summary.md`、`commands.sh`、`manifest.json`；生成命令和模板不代表任何层已执行。显式加 `--with-l4a-stack` 才先启动 harness，并在 `evidence/` 下冻结当前 `L4A` state / URL；该启动继承 formal gameplay 的 active LLM provider preflight，缺少 `OASIS7_LLM_MODEL` / 等价 `config.toml` 时会在 harness 启动前 fail-fast。离线 JSON、部分输出及重试规则见 [L4-C06](#l4-toolchain-validation)。
- 最低完成定义：至少回填 review packet、`producer_system_designer` / `qa_engineer` 角色卡，以及命中的其余角色卡与 persona cards；只跑 harness / S6，不回填这些卡片，不算 `L4A` 完成。
- 结论边界：这一层可以回答“synthetic 看起来会不会继续玩”，不能直接回答“真人是否真的想继续玩”。
- native 抓图：仅 fallback（Web 无法复现或 native 图形链路问题）。

<a id="local-selection-section-11"></a>
### L4B 具身 agent 试玩层
- 目标：验证 agent 实际进入 formal player surface、执行真实操作链路后，是否表现出可持续继续游玩的行为与可解释的玩家杠杆判断；这一层的设计目标是尽可能逼近真人评审“还想不想继续玩”的判断效果。
- 默认目标：使用候选 release Viewer 产物，由 agent 经正式 UI 完成真实玩家动作、核对可归因世界结果，并根据结果作出下一步决策。URL 取自本次 harness/producer 的实际输出；登录、操作和采证绑定同一 owned browser session。独立试玩的输入、有限时长和结果合同沿用[自主试玩设计](../../../doc/testing/governance/agent-runtime-self-playtest.design.md#6-接口与数据合同)。记录实际 `execution_mode`；固定脚本路线不能改名为自主规划证据。
- 构建与驱动前置：release 不安装 `__AW_TEST__`，即使 URL 带 `test_api=1` 也不安装。需要测试 API 的受控回归必须显式使用 `build:viewer:visual-test` 的隔离产物，并启用测试查询参数；它只证明所声明的测试范围，不能代签 release UI。先核对实际产物和驱动能力，能力不匹配时在登录/玩法等待前停止并留痕；不要为通过测试给 release 注入测试 API。
- 实际操作会话：默认 `hosted_public_join` 从 guest 识别开始，经正式登录/注册成为 authenticated；恢复会话也须核对当前 player 和 gameplay readiness 后再提交。准备者另开的 headed 窗口不能代签执行会话的登录。缺账号/配置、登录失败或 player 不一致分别记 blocker；不得自动签发 Hosted 身份或静默切换 `trusted_local_only`。凭据不进入日志、截图或卡片。
- 当前工具差距：在 `27db6f894bd106e9a4fee9ee3062cd8fd86e1056` 核对的 `./scripts/run-playability-l4b-agent.sh --l4-manifest <artifact>/manifest.json` 仍依赖测试 API、分开创建 producer/headed 与 automation session，并缺少实际操作会话的 Hosted 登录编排；其自动评分和早退结果也未满足下述合同。`commands.sh` 仍包含该旧入口，不能仅因生成成功就把它当作已验证的默认 L4B。[#4438 的关闭决定](https://github.com/nil-studio/oasis7/issues/4438#issuecomment-6127544475) 已在文档 PR #4641 承接后以 `not_planned` 停止独立跟踪；它仅为历史来源。L1 正式 UI/实际会话前置、L2 入口边界与 L3 scaffold 输出要求仍由现行合同保留，关闭不表示实现或验收完成；本次文档不增加尚未实现的 runner 参数。
- 与 `L4A` 的衔接：scaffold 还复制 `l4b-agent-playtest-card.md`、生成 `optional-internal-human-corroboration.md`。完整 `L4` 至少收口 `L4A` packet / cards、当前尝试的 `L4B` agent 卡和最终 `l4-summary.md`。已有启动部件可用于准备 release 环境；能否形成 L4B 以实际会话和下述证据为准，不以启动器名称判定。
- 执行结果：每次尝试独立保留 [RunResult](../../../doc/testing/governance/agent-runtime-self-playtest.design.md#6-接口与数据合同)，summary 显式引用 `current_attempt`、结果和证据路径。沿用 `preparing -> ready -> playing -> verifying -> reported -> cleanup`，阻断、取消和中断也记录已到阶段、停止原因、清理结果及未覆盖项；缺前置是 `blocked`，未知是 `inconclusive`，已执行且违反约定才是 `fail`。新尝试不能借旧成功产物通过。旧 runner 未完成该写出合同前，使用新 artifact 并保留已评审卡片，缺 RunResult 明确写缺失。
- 最低完成定义：agent 实际游玩、具备当前尝试的动作/结果/后续决策证据，RunResult 与 `l4b-agent-playtest-card.md`（或等价正式卡片）已落盘，再由 `producer_system_designer` / `qa_engineer` 审阅 `L4B` verdict。只有启动、截图、时间/进度增长或 ACK，不足以填写 `agent_continue_observed`、玩家杠杆满分或 `world_activity_only=no`。五分项分别需要动作、可归因变化、结果解释、新决策与继续理由；缺观察保持未知。无实际试玩时 L4B 为 `missing`，不能把登录失败解释为 agent 不想玩。
- 评审归属：runner 只追加当前尝试的事实；自动产物和旧 runner 导入默认 `unreviewed`，不能覆盖已经评审的最终 verdict。`unreviewed` 是评审占位状态，与执行 verdict、`go/watch/hold/block` 分开；重评须绑定当前候选和尝试，并保留旧结论。
- 结论边界：这一层可以回答“agent 在真实操作链路里是否表现出继续玩的倾向”，并应尽量逼近真人评审效果，但仍不能自动等价于 `L5` 真实人类或外部市场验证。
- 可选内部真人佐证：制作人试玩 / QA headed rerun 仍可沿用 `./scripts/run-producer-playtest.sh`；如执行，必须把结果写入 `optional-internal-human-corroboration.md` 或等价正式卡片，并在 `l4-summary.md` 里明确它是 `L4B` corroboration / contradiction，而不是新层级。只有人类试玩而没有对 `L4B` 的对照说明，不算合格佐证。
- source-tree Viewer Web 开发态统一通过 `run-launcher-stack.sh`（通常由 `worktree-harness.sh` 或 `run-producer-playtest.sh` 调用）并走 freshness gate；当 `crates/oasis7_viewer/viewer.html`、`viewer.js`、`viewer_first_agent_claim_evidence.html`、`package.json`、`package-lock.json`、`vite.software-safe.config.mjs`、`scripts/`、`software_safe_src/` 或相关静态资源比 `dist/` 更新时，默认应优先重建 fresh dist。重建时由 canonical `viewer.html` 与 claim fixture 生成 `dist/software_safe.html`、`software_safe.js` 和 `software_safe_first_agent_claim_evidence.html`；freshness / dist copy contract 会验证这些 outputs。

<a id="l4-toolchain-validation"></a>

### L4 工具链合同验收

下表承接 [L4 工具链 PRD](../../../doc/testing/prd.md#l4-build-driver)与 [testing design](../../../doc/testing/design.md)。它是实现修复时的定向验收矩阵；文档链接/格式检查通过不表示这些运行场景已经执行。每个适用场景按[来源到场景记录](../../../doc/testing/governance/agent-runtime-self-playtest.design.md#selftest-source-scene)绑定候选、实际产物、配置/会话、命令或 UI 动作、原始证据和逐项 verdict。Hosted、浏览器、真实 provider 及玩法采证只在对应执行任务授权的范围与预算内进行。

| 场景 | 操作与正/负路径 | 必须核对的结果 | 执行范围与证据边界 |
| --- | --- | --- | --- |
| L4-C01 构建与驱动 | 分别检查 canonical/compat 页面 × release/visual-test；release 加 `test_api=1`，测试产物分别启用和省略/关闭测试参数；用要求 API 的驱动连接 release | 两种入口保留兼容语义；release 始终无 API，测试产物仅显式启用时安装；驱动不匹配在登录/玩法等待前停止并报告实际 profile | 定向构建/浏览器能力检查；只证明该产物与驱动合同，不形成继续游玩结论 |
| L4-C02 Hosted 会话 | 在实际执行 session 测 clean guest、正式 UI 登录成功、已认证恢复、缺配置、登录失败和另一窗口已登录但执行 session 未登录；操作前比较 player | 仅同一实际 session 的 authenticated/player/readiness 可放行；失败分阶段留痕，不自动签发身份，不回退 trusted local | 使用获授权的测试账号/环境；W3/transport 诊断或另一会话不能替代 Hosted 产品链路，凭据不进入证据 |
| L4-C03 执行终态 | 对可创建 artifact 的启动、能力检查、登录、操作及采证失败设置受控故障；另测取消、中断、清理失败和“旧成功后新阻断” | 每次保留独立结果和停止阶段，`current_attempt` 指向新尝试；缺前置/未知/违约分别归类，清理结果不伪装玩法结果；旧汇总不覆盖当前阻断 | 先用受控 fixture 检查结果写出与指针，再用适用环境验证真实故障；若输出目录本身不可写，stderr/退出结果明确说明无法落盘，不能声称有结果文件 |
| L4-C04 事实与判断 | 提供只有 progress/ACK/player 一致的样本、完整五项观察样本、缺一项样本；对已评审卡片重跑事实采集 | 机械事实不自动产生继续结论、满分或非环境推进判断；五项逐项引用证据，缺项未知；自动采集不覆写已评审 verdict，固定脚本如实记录执行模式 | fixture 可检查写入归属；真实继续倾向、因果与理解必须来自实际会话和评审，不能由 fixture 代签 |
| L4-C05 兼容产物与操作入口 | 对照本手册、game-test、Viewer entry compatibility；在 L4-C01 四格中分别执行 alias 生成、dist copy 与 stale-dist rebuild，并复核 opt-in 正负例；不同 worktree 使用各自实际 URL/session | 所有兼容产物保留，复制/重建前后类型一致且不覆盖另一类输出；无固定端口、跨会话假定或 release 测试 API 等待；错误 URL/session 明确阻断，原锚点保留 | 文档链接检查、alias/copy/freshness 定向回归与适用浏览器验证；历史 URL 保留为历史证据，不当当前默认 |
| L4-C06 离线 scaffold | 不带 `--with-l4a-stack`，以普通、含空格、含单引号的合法新目录运行 `--json`；再用已存在目录重试，并模拟生成后失败 | 成功 stdout 为单个 JSON 对象且退出 0；`run_id/output_dir/packet_path/summary_path` 与 manifest 一致，`manifest_path` 指向它；已存在目录退出 2 且不改原文件，部分输出失败明确范围并非成功 | 纯离线产物验收，不启动游戏/模型。shell 到 Python 序列化及路径回归仍需实际实现与验收；#4438 仅为已关闭的历史来源，不能在本次文档验证中记为通过 |

L4-C05 保留已有三条回归入口：[alias 生成](../../../crates/oasis7_viewer/scripts/viewer-compat-aliases.test.mjs)、[dist copy](../../../scripts/tests/copy-viewer-web-dist.test.sh)、[stale-dist fallback](../../../scripts/agent-browser-viewer-dist-freshness-test.sh)。在实现验收中还须补齐上述两类构建的类型保持断言与实际入口采证，不能把现有 fixture 通过直接当作全部四格已覆盖。

Scaffold 操作语义：`--json` 是已有 CLI 选项，成功的五字段摘要应只占 stdout，诊断写 stderr。若命令非零退出，即使目录已有卡片或 manifest，也只算部分输出；保留现场、检查失败原因，并为新尝试选择新目录/`--run-id`，不要自动删除或覆盖旧证据。`commands.sh` 只记录待执行步骤，其存在和可执行位不证明 L4A/L4B 成功。

<a id="playability-l5"></a>
### L5 真实人类 / 受控线上验证层

- 目标：验证真实人类或受控外部玩家在真实时间、注意力和机会成本约束下，是否仍愿意继续玩；这是 `L4B` 之上的正式验证层。
- 入口：limited preview、liveops 反馈回流、真实玩家 session、受控人工试玩样本。
- 受控首局操作：按[首局真人试玩手册](../../../doc/testing/manual/first-session-human-playtest.manual.md)准备候选、筛选目标玩家并主持两次会话，保留独立完成、提示、停止和回访的原始记录；预约回访与主观意愿不推导自然留存。
- 结论边界：只有到这一层，才能正式回答“真实人类/真实环境里是否仍想继续玩”；内部真人 spot-check 仍只算 `L4B` 的可选校准，不单列新层。
- 说明：长稳、压力和 soak 仍属于测试套件层（如 S8/S10），不是这里的 playability `L5`。

<a id="playability-review-persona-and-claim"></a>
### Playability review、persona 与 claim 收口
- L4A packet 记录 change scope、target claim、formal surfaces、evidence、blockers、roles、personas、questions 与 target lane；card 必须区分直接证据、推断、未证明项和 follow-up。输入不足写 `insufficient_input`，只转述他人结论写 `secondary_review_only`。
- 默认先由 `producer_system_designer` 与 `qa_engineer` 审核，按 surface 追加 viewer/agent/runtime/WASM 角色；涉及 limited-preview 或外部 claim 时追加 `liveops_community`。角色 review 完整只构成 L4A。
- persona 仅按主观风险选择 `new_player_confused`、`impatient_action_player`、`systems_optimizer`、`narrative_curiosity_player`、`chaos_tester`，并回流标准角色。多 persona 同节点负面或发现 exploit/dominant strategy/softlock 时升级工程角色与 L4B；persona 不是正式角色，不能单独给 L4B、L5 或 stage verdict。
- `block`: formal surface 不稳定或没有稳定玩家杠杆；`hold`: L4A 未支持 continue 或 L4B 有高价值反证；`watch`: L4B 缺失/样本薄/与校准冲突；`go`: 仅当目标 claim envelope 内 L1-L3、需要的 L4A/L4B 无高价值反证且 L5 无新反证。producer 定义 claim envelope，QA 守证据边界。
