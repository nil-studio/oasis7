# oasis7 Runtime：WASM Docker 确定性构建与工件治理管线设计

- 专业 owner：`wasm_platform_engineer`；生命周期：active professional authority，目标合同不等于已实现。
- 文档与静态源码核对：`nil-studio/oasis7`，`f97f2253cdcb163bf984e3c90d59d792fe1c9b19`，2026-10-15；本次没有运行 Cargo、Docker、runtime、跨宿主或发布验证。

## 1. 问题、目标与非目标

目标是让发布级 WASM 的构建输入、canonical bytes 和 receipt 可以独立核对，并区分 Linux stable、真实跨宿主和生产 release 三层证据。配对 PRD 的原 SC/AC/NFR、阈值和责任不变；下方原详细设计继续约束构建、manifest、source compile 与证据流程。不改变代码、CI、ABI、安全政策或产品验收，不将 recipe digest 等同执行镜像身份。

## 2. 上游约束与相关角色

配对 PRD 拥有构建专业义务；runtime/release owner 拥有生产工件接收和策略；QA 拥有同候选环境及组合结论。DWE-001 的确定性结果需要稳定工件输入，但跨宿主 build hash 不是权威结果；DWE-004 的历史版本需要可验证工件，但工件 receipt 不决定 canonical block 的 governing version。Docker 编排与 env 命名仅在相应机制范围不独立新增玩家要求。

### 2.1 需求承接与分配表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 具体 obligation 与适用条件 | 本设计条款（path#anchor） | 外部 owner / dependency | 明确排除或未覆盖范围 |
| --- | --- | --- | --- | --- |
| [SC-1](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-1) | SC-1: 同一 commit 在 macOS 与 Linux 上通过同一 pinned Docker builder image 构建时，得到的 canonical packaged wasm hash 一致率为 `100%`。 | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [SC-2](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-2) | SC-2: 发布级模块工件只产生一个 canonical publish hash，来源固定为 `linux-x86_64` 容器构建；宿主平台不再写入独立发布 hash。 | [单 canonical 发布 hash](#build-publish-hash-contract) | 构建与 identity sync owner | 不证明治理激活、签名或历史工件长期可用。 |
| [SC-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-3) | 同版本模板输入闭包、稳定编码和 legacy 证据隔离 | [版本化源码输入](#build-source-input-rule) | wasm_build owner；builder/suite/identity consumer | 不替代 WASM hash、历史 activation 或发布授权 |
| [SC-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-3) | SC-3: build receipt 必须能追溯 `builder_image_ref + builder_image_digest + container_platform + source_hash(含模块本地 path 依赖闭包) + build_manifest_hash + wasm_hash + canonicalizer_version`。 | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | wasm_platform_engineer；identity sync owner | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 |
| [SC-4](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-4) | SC-4: runtime 与节点执行路径默认只接受 Docker canonical build 产生的 wasm binary 与其 identity/release evidence，不要求节点重新编译源码。 | [Builtin materialization 与 binary 消费](#build-materialization-contract) | runtime artifact loader；identity owner | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 |
| [SC-5](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-5) | SC-5: `ModuleSourcePackage` 的生产发布路径不得继续依赖 runtime 进程在宿主机直接编译；必须迁移到同一 Docker builder 或显式 gated 为 dev/test only。 | [生产 source compile 边界](#build-source-policy-contract) | runtime_engineer；生产入口 owner | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 |
| [SC-6](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-6) | SC-6: 发布候选要宣称“跨宿主 determinism 已收口”时，必须归档至少一条 `linux-x86_64` 与一条 Docker-capable `darwin-arm64` 的 canonical summary / release evidence；Linux-only gate 只能代表稳定基线，不能代表跨宿主 closure。 | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [SC-7](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-7) | SC-7: 生产 runtime / node 入口必须默认关闭 builtin manifest fallback、本地 identity hash 签名、本地 finality signing 与 runtime source compile，保证 binary-only policy 是生产默认行为而不是测试显式开关。 | [生产 release policy 与授权](#build-release-policy-contract) | runtime_engineer；release/trust owner | 未重新核实全部生产入口、签名/最终性或发布状态。 |
| [SC-8](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-8) | SC-8: 跨宿主 Docker release evidence 必须可被包装成 node-side attestation proof payload，并进入 `ModuleReleaseSubmitAttestation.proof_cid`；仅存在于 CI artifact 的 report 不能单独视为生产 closure。 | [Node-side proof assembly](#build-node-proof-contract) | 发布节点 proof assembler；release/trust owner | 仅验证设计；本次没有运行 proof assembly、签名、提交或共识验证。 |
| [SC-9](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-9) | SC-9: Docker-first canonical build 链路的 operator env key 必须统一到 `OASIS7_WASM_*` 当前入口；不得再保留任何旧品牌前缀作为有效运行入口，避免 host wrapper、builder image、sync/check 与 build receipt 采集口径分叉。 | [Operator env 命名](#build-env-contract) | 构建维护者；runtime materializer owner | 命名检查不证明构建、可用性或发布权限。 |
| [PRD-WORLD_RUNTIME-020](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-020) | PRD-WORLD_RUNTIME-020: As a `wasm_platform_engineer`, I want publishable WASM to be built only inside a pinned Docker builder image, so that host platform differences stop influencing release hashes. | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | wasm_platform_engineer；容器构建维护者 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 |
| [PRD-WORLD_RUNTIME-021](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-021) | PRD-WORLD_RUNTIME-021: As a 发布节点运营者, I want each artifact to carry a build receipt that binds builder image digest, source hash, build manifest hash, and canonical wasm hash, so that social verification no longer depends on “which laptop built it”. | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | wasm_platform_engineer；identity sync owner | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | PRD-WORLD_RUNTIME-022: As a `runtime_engineer` / `qa_engineer`, I want runtime to consume only Docker-canonical binaries and CI to compare Docker outputs across hosts, so that drift is blocked before execution. | [Builtin materialization 与 binary 消费](#build-materialization-contract) | runtime artifact loader；identity owner | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 |
| [AC-1](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-1) | AC-1 (PRD-WORLD_RUNTIME-020): 必须新增并固定一份 WASM builder Docker image，镜像引用必须以 digest pin；所有 publishable wasm 构建都通过 `docker run` 进入该镜像。 | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | wasm_platform_engineer；容器构建维护者 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 |
| [AC-2](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-2) | AC-2 (PRD-WORLD_RUNTIME-020): builder image 必须封装 Rust toolchain、`rust-src`、`wasm32-unknown-unknown` 目标、linker/canonicalizer 所需依赖，并把这些版本信息收敛到 `build_manifest_hash`。 | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | wasm_platform_engineer；容器构建维护者 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 |
| [AC-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-3) | AC-3 (PRD-WORLD_RUNTIME-020): `scripts/build-wasm-module.sh` 的 canonical path 必须改为 Docker wrapper；publishable 构建不再保留 host-native cargo fallback。 | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | wasm_platform_engineer；容器构建维护者 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 |
| [AC-4](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-4) | AC-4 (PRD-WORLD_RUNTIME-021): 发布级 hash manifest 目标态只允许写入单个 canonical token：`linux-x86_64=<sha256>`；`darwin-arm64` 不再作为发布 hash 来源。 | [单 canonical 发布 hash](#build-publish-hash-contract) | 构建与 identity sync owner | 不证明治理激活、签名或历史工件长期可用。 |
| [AC-5](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-5) | AC-5 (PRD-WORLD_RUNTIME-021): build receipt 至少绑定 `builder_image_digest + container_platform + source_hash(含本地 path 依赖闭包) + build_manifest_hash + wasm_hash + canonicalizer_version`，并进入 identity/release evidence。 | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | wasm_platform_engineer；identity sync owner | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 |
| [AC-6](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-6) | AC-6 (PRD-WORLD_RUNTIME-022): multi-runner CI 必须比较“相同 Docker builder 在不同宿主上产出的 canonical hash”，而不是继续比较 host-native cargo 输出。 | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [AC-7](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-7) | AC-7 (PRD-WORLD_RUNTIME-022): runtime 与节点执行路径默认只接受 canonical Docker build 产物；节点不通过重新编译源码参与执行合法性判断。 | [Builtin materialization 与 binary 消费](#build-materialization-contract) | runtime artifact loader；identity owner | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 |
| [AC-8](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-8) | AC-8 (PRD-WORLD_RUNTIME-022): `compile_module_artifact_from_source` 的生产路径必须迁移到外部 Docker builder 或直接禁用；runtime 进程内 host 直编只允许在 dev/test 模式下显式开启。 | [生产 source compile 边界](#build-source-policy-contract) | runtime_engineer；生产入口 owner | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 |
| [AC-9](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-9) | AC-9 (PRD-WORLD_RUNTIME-021/022): 若 GitHub-hosted CI 因 runner 能力不足只能保留 Linux-only stable gate，PRD / project / evidence 报告必须把跨宿主 evidence 标记为 pending，直到导入 Docker-capable macOS summary 为止。 | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [AC-10](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-10) | AC-10 (PRD-WORLD_RUNTIME-022): production 运行入口必须提供 release security policy 绑定证据，证明 fallback / 本地签名 / runtime source compile 默认关闭；仅在测试里调用 `enable_production_release_policy()` 不足以视为完成。 | [生产 release policy 与授权](#build-release-policy-contract) | runtime_engineer；release/trust owner | 未重新核实全部生产入口、签名/最终性或发布状态。 |
| [AC-11](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-11) | AC-11 (PRD-WORLD_RUNTIME-021/022): release evidence 除了 CI/report 汇总外，还必须存在 node-side proof payload 打包与 attestation submit 入口，使 `builder_image_digest/container_platform/canonicalizer_version` 可作为发布节点提交的正式证明字段进入共识链路。 | [Node-side proof assembly](#build-node-proof-contract) | 发布节点 proof assembler；release/trust owner | 仅验证设计；本次没有运行 proof assembly、签名、提交或共识验证。 |
| [AC-12](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-12) | AC-12 (PRD-WORLD_RUNTIME-020/021): `scripts/build-wasm-module.sh`、`scripts/sync-m1-builtin-wasm-artifacts.sh`、`scripts/ci-m1-wasm-summary.sh`、`tools/wasm_build_suite` 与 `docker/wasm-builder/Dockerfile` 必须只写入或读取 `OASIS7_WASM_*`；wrapper usage、错误提示、容器注入 env 与 build receipt 元数据采集不得再接受任何旧品牌前缀作为有效运行入口。 | [Operator env 命名](#build-env-contract) | 构建维护者；runtime materializer owner | 命名检查不证明构建、可用性或发布权限。 |
| [AC-13](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-13) | AC-13 (PRD-WORLD_RUNTIME-021/022): builtin wasm materializer、release manifest fallback 与 DistFS root override 的 runtime env key 必须只读取 `OASIS7_BUILTIN_WASM_*`；Docker-first build 已完成品牌迁移后，runtime 取件/抓取/编译 fallback 不得继续接受任何旧品牌前缀作为有效运行入口。 | [Operator env 命名](#build-env-contract) | 构建维护者；runtime materializer owner | 命名检查不证明构建、可用性或发布权限。 |
| [NFR-WDBP-1](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-1) | NFR-WDBP-1: 同一源码、同一 builder image digest、同一 `linux-x86_64` container platform 的 canonical wasm hash 可复现率必须为 `100%`。 | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [NFR-WDBP-2](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-2) | NFR-WDBP-2: Docker canonical build 失败日志必须在一次执行内定位到 `builder_image_digest`、`module_id`、`expected`、`actual` 或容器入口失败原因。 | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | wasm_platform_engineer；容器构建维护者 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 |
| [NFR-WDBP-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-3) | NFR-WDBP-3: 发布级 hash manifest 不再依赖宿主平台集合扩容；宿主平台差异不应影响发布 hash 空间。 | [单 canonical 发布 hash](#build-publish-hash-contract) | 构建与 identity sync owner | 不证明治理激活、签名或历史工件长期可用。 |
| [NFR-WDBP-4](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-4) | NFR-WDBP-4: 本地默认路径在无显式授权时不得修改 tracked manifest / identity；CI 也不得写入。 | [单 canonical 发布 hash](#build-publish-hash-contract) | 构建与 identity sync owner | 不证明治理激活、签名或历史工件长期可用。 |
| [NFR-WDBP-5](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-5) | NFR-WDBP-5: 生产态 `ModuleSourcePackage` 不得要求 runtime 节点本地具备 Docker 才能执行共识路径。 | [生产 source compile 边界](#build-source-policy-contract) | runtime_engineer；生产入口 owner | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 |
| [NFR-WDBP-6](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-6) | NFR-WDBP-6: 发布证据报告若缺少 `darwin-arm64` Docker canonical summary，必须在机器可读输出中明确标示 `cross_host_evidence_pending=true` 或同等阻断状态，避免把 Linux-only 结果误判为 full closure。 | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [NFR-WDBP-7](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-7) | NFR-WDBP-7: 生产入口 hardened release policy 的默认值必须可由自动化验证，不允许依赖人工约定或测试专用辅助调用。 | [生产 release policy 与授权](#build-release-policy-contract) | runtime_engineer；release/trust owner | 未重新核实全部生产入口、签名/最终性或发布状态。 |
| [BUILD-01](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-1) | 固定 image/platform/source/tooling/wasm 身份与单 token；分项检验，不以 scope fixture 代签 | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | wasm_platform_engineer；identity sync owner | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 |
| [BUILD-02](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-2) | 同候选实际 Linux+Darwin Docker summaries；Linux-only 为 partial | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | node proof、production source compile 与 materializer fallback 分别核对，不能互相代签 | [生产 release policy 与授权](#build-release-policy-contract) | runtime_engineer；release/trust owner | 未重新核实全部生产入口、签名/最终性或发布状态。 |
| [BUILD-01](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-1) | 固定 Docker/platform，拒绝不可用 Docker 与自定义错误镜像；recipe 与执行 ID 分离 | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | wasm_platform_engineer；容器构建维护者 | 仅 BUILD-01 的镜像/平台编排子范围；recipe provenance 不代签 image bytes；工件关系按本表其他行独立保留。 |
| [BUILD-01](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-1) | 只写一个 canonical linux-x86_64 token，拒绝输出/清单错配 | [单 canonical 发布 hash](#build-publish-hash-contract) | 构建与 identity sync owner | 不证明治理激活、签名或历史工件长期可用。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | production source compile 拒绝与 dev/test opt-in 独立验证 | [生产 source compile 边界](#build-source-policy-contract) | runtime_engineer；生产入口 owner | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | 缺失/伪造 node proof 不得用 CI artifact 代签 | [Node-side proof assembly](#build-node-proof-contract) | 发布节点 proof assembler；release/trust owner | 仅验证设计；本次没有运行 proof assembly、签名、提交或共识验证。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | materializer fetch/compile/cache 与 action-level policy 分开核对 | [Builtin materialization 与 binary 消费](#build-materialization-contract) | runtime artifact loader；identity owner | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | 同候选真实跨宿主 Docker compare，缺 Darwin 为 pending | [跨宿主 summary 与候选证据](#build-cross-host-contract) | qa_engineer；真实 Docker-capable runner owner | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | runtime 消费合法 binary；生产源码编译必须外移或关闭 | [生产 source compile 边界](#build-source-policy-contract) | runtime_engineer；生产入口 owner | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | 生产入口有效策略与拒绝行为不可由测试辅助调用代签 | [生产 release policy 与授权](#build-release-policy-contract) | runtime_engineer；release/trust owner | 未重新核实全部生产入口、签名/最终性或发布状态。 |

## 3. 当前状态、目标状态与差距

| 对象 | 已静态核实的当前实现 | 目标/剩余差距 |
| --- | --- | --- |
| wrapper / 镜像 | Docker-only canonical wrapper 捕获 `SELECTED_BUILDER_IMAGE_ID`，执行该不可变 local ID；默认镜像特定 variance/rebuild 分支保留配置 recipe digest | 原 pinned-image 目标仍有效；receipt 字段不足以单独证明执行镜像字节恒等，不能把差异静默解释为目标完成 |
| source / receipt | build suite 调用共享 source closure，计算 canonical packaged wasm SHA-256；dry-run 不产出这些摘要 | 真实模块依赖闭包、镜像、tooling、输出和 receipt 需同候选核对；本次仅源码与测试定义审读 |
| production policy | `ReleaseSecurityPolicy::production_hardened()` 四项 false；`Default` 四项 true；生产入口须明确绑定 hardened | 构造器存在不证明所有实际入口；原阶段证据不代签新候选 |
| materializer | 本地 CAS/远程候选校验，fetch miss 后仍可编译/缓存；不接收 receipt、identity 或 release policy | action source compile 门禁不覆盖该 fallback；完整接收合法性由外围 authority 判断 |
| cross-host / proof | verifier 比较 summaries 字段和 hashes；workflow 定义真实 Docker 环境；历史 run 另保留 | 未运行当前 candidate 双宿主、proof assembly 或实际发布；字段一致不是独立镜像字节证明 |

## 4. 边界与结构

源码与锁文件进入 build suite；wrapper 选择执行镜像；packager 产生 wasm bytes/hash；sync/identity 将这些材料关联至发布清单；runtime/materializer 获取字节，release/trust 决定可否接收。DistFS/CAS 只提供 hash-bound 材料，不能取得最终写入权或世界可服务状态；此边界沿用 [DCS 不变量](../../product/world-infrastructure/distributed-consensus-and-state-availability.prd.md#2-边界与不变量)。版本选择、activation、历史 replay 由 [builtin identity 接收器](../../p2p/consensus/builtin-wasm-identity-consensus.design.md#builtin-artifact-version-binding)、[模块生命周期](../module/module-lifecycle.md#sr2-activation-contract)及 runtime authority 承担。

## 5. 关键运行流程

1. 固定模块/source closure、tooling、builder 配置与 canonical platform；Docker 不可用或自定义镜像不匹配即失败，不生成 native 发布替代物。
2. wrapper 捕获 immutable local image ID 后运行容器；build suite 在非 dry-run 路径编译、canonicalize、hash 并写 receipt。
3. sync/check 对照适用模块 manifest/identity/receipt；错误保留诊断，不能自动写第二个宿主发布 token。
4. 同候选双宿主 summary 对账后形成相应构建结论；缺 Darwin 只留 Linux stable / cross-host pending。
5. 发布节点独立装配 proof，生产 runtime 独立验证 policy/trust；失败停在该层，built 或 receipted 不意味着激活/最终化。重新构建应重核全部输入；本设计不新增构建事务、自动重试或发布幂等保证。

## 6. 接口与数据合同

<a id="sr2-build-contract"></a>
### 6.1 Build identity 与 proof join

保留旧接收锚点作为分项入口，避免已有消费者失联。原 BuildReceiptIdentityV1 target projection 保留 `{builder_image_ref:Id,builder_image_digest:Id,container_platform:"linux-x86_64",source_hash:Hash32,build_manifest_hash:Hash32,wasm_hash:Hash32,canonicalizer_version:Id}`；digest 的原目标格式为 `sha256:` 加 64 lowercase hex，source_hash 覆盖本地 path dependency closure。该 projection 不替换现行 JSON schema，也不证明其字段已签名或独立可信。

- Recipe provenance：当前 `builder_image_digest()` 在配置值非空且不同于 actual ID 时返回配置 recipe digest；它进入 receipt 与 build_manifest_hash。
- 执行镜像身份：wrapper 先捕获 `SELECTED_BUILDER_IMAGE_ID`，验证其格式后直接传给 docker run，不在执行时重新解析 mutable tag。默认镜像允许指定 variance，或重建后产生不同 local ID；自定义镜像不匹配仍拒绝。
- Artifact identity：canonical packaged bytes 的 SHA-256 是独立输出。recipe 相等、local image ID 和 artifact hash 三者不能互相替代；receipt 不独立证明所执行镜像字节恒等。

原 pinned image/同镜像目标与上述 recipe 行为的差距由 builder/release owner 另行裁决；本次不选择新的镜像政策、不改变安全要求，也不凭静态核读宣布该目标满足。

<a id="build-wrapper-contract"></a>
### Docker wrapper 与固定构建环境

产品适用性：N/A；reason=Docker调用与容器路径组织本身不独立定义玩家结果；scope=wrapper编排、工具封装和运行错误定位；不排除receipt与实际工件关系。

具体流程、字段和原约束见 [原详细设计](#build-wrapper-detail)。wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。

固定 `linux/amd64` 容器与 `linux-x86_64` canonical token；路径映射、只读源码/可写输出、locked toolchain 与无 native fallback 仍按原 §5.1/5.2；实际 local image ID 与 recipe digest 按 §6.1 分离。

容器内的 native producer、build script 与过程宏使用仓库共享 installer 固定的 mold 3.0.0。镜像在安装 producer 前验证 mold archive 摘要和可执行 C smoke，安装后检查 `wasm_build_suite` 的 ELF linker 标记；只设置 `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/opt/oasis7-mold/3.0.0-v1/bin/oasis7-mold-gcc`，WASM target 不配置 mold，也不从宿主转发 linker 路径。候选执行要求该精确 host linker，并拒绝 WASM linker override；没有 candidate evidence 的历史入口沿用各自原合同。

共享 installer 的完整 bytes 进入 producer recipe，并在镜像内同路径保留供源码身份核验。Dockerfile 的安装步骤、顺序和环境必须与该固定配置相符，批量复用镜像时继续核对完整环境。installer、Docker context 或批量构建入口变更选中 m1/m4/m5 全部 WASM gate；producer recipe 变化须用新配方真实重建全部 37 个模块，再按[工程候选基线约定](#build-source-input-rule)刷新候选文件，不能给旧产物重写 receipt。历史 release 文件及其原始生成身份保持。

<a id="build-receipt-contract"></a>
### Receipt、源码闭包与工件摘要

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节下述局部范围，完整产品义务与未证明边界不变。

具体流程、字段和原约束见 [原详细设计](#build-suite-detail)。仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。

源码摘要复用共享算法，覆盖模块本地 path dependency closure、适用 Cargo.lock、模块实际构建 workspace 的 manifest，以及本地依赖实际继承配置的 owning workspace manifest。workspace 的源码根定位与内容输入按下节区分；纳入的 manifest 去重并使用稳定相对路径标签，查找或读取失败显式拒绝，不扩大为整个仓库扫描。build manifest 绑定 profile/target/tooling/canonicalizer/recipe 等输入；wasm_hash_sha256 只取 canonical packaged bytes。`dry_run` 的 source/hash/receipt 输出为 None，不是构建证据。

<a id="build-source-input-rule"></a>
#### 版本化源码输入闭包与旧 receipt

Trace ID: O7-REQ-6bf0b127-1fdf-4912-9106-48f146b9f867

本节是 source-input 规则、编码与迁移的唯一工程 authority，由 `oasis7_wasm_build` owner 维护；builder、build suite 和 builtin identity sync/check 共同消费同一实现，不在消费者重写路径清单或 fallback hasher。它细化 [SC-3/AC-5](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-3) 的源码—工件绑定，并承接上节 DWE-004 的工件身份子范围，不新增 governing version、ABI 或发布权限。目标由 [#5104](https://github.com/nil-studio/oasis7/issues/5104) 跟踪。

**闭包与有界发现。** 保留上节模块、Cargo 本地依赖、适用 workspace manifest、lockfile、包内 Cargo/build/src/wit/.cargo/assets 的输入覆盖。Cargo metadata 返回的实际 `workspace_root/Cargo.toml` 始终纳入，保留该构建的 profile、patch、resolver 等配置；对属于其他 workspace 的本地依赖，只有其 manifest 实际使用 workspace 继承时才纳入 owner 内容。继承判定解析真实 TOML，覆盖 package 字段、dependencies/build-dependencies/dev-dependencies 及 target 下对应依赖表的 `workspace = true`，以及 lints 继承；注释和 package metadata 中的同名字样不构成继承。适用 lockfile 与包内输入仍独立纳入，不能用未继承 owner 的排除规则删去它们。

所有由 Cargo 确认的 owner 仍参与共同源码根定位，是否记录其文件内容不改变相对路径的解释。自包含 SDK/ABI 所属的外部 workspace 不因成员关系进入摘要；其无关根 manifest 文本变化不应使模块身份失效。调整依赖的 workspace 归属或源码布局仍须核对源码根与相对路径声明，不属于无关配置内容的变更。额外输入不能靠“构建参数已记录”替代内容摘要。第一阶段只纳入实际依赖的已知共享模板：`crates/oasis7_builtin_wasm_modules/_templates/` 下 `m4_factory_module_template.rs`、`m4_product_module_template.rs`、`m4_recipe_module_template.rs`。各 wrapper 只纳入自己实际 include 的模板，不把三文件统一附给所有模块，也不扫描整个仓库或默认信任任意包外路径。

额外依赖由受版本管理的精确路径/依赖边声明限定，读取者校验声明与支持的字面量 `include!`、`include_str!`、`include_bytes!` 输入一致，递归至已声明的传递输入；同文件去重、循环显式拒绝。声明自身是该模块的输入；与该模块无关的其他声明不能改变其摘要。第一阶段已知三模板没有传递 include；今后引入传递文件、包外 build-script 数据或生成源码输入，必须先增加精确声明并覆盖回归，不能默默漏掉。

路径相对于声明的固定源码根，用 `/` 标签；include 的 `..` 只用于相对源文件解析，归一化后必须是允许的精确文件且仍在源码根内。拒绝绝对路径、越界、symlink 逃逸、非 UTF-8/歧义路径、丢失/不可读文件；不以 lossy path 编码消除差异。不得跟随未知目录递归或任意读取宿主环境。

这不是通用 Rust 宏求值器。当前受支持 lane 只接受能静态核对的字面量 include 和明确声明的构建输入；`concat!`/环境驱动路径、未知生成输入或不支持的宏形态不能以“未发现文件”声称闭包完整，应返回 unsupported-input 并停止生成新规则 receipt。build script 不能靠列出 `build.rs` 本身就证明其外部文件已覆盖。新增支持的解析/声明形式属于规则变更，必须同时更新 producer、消费者与测试；不扩大为所有任意 Rust 项目的完整依赖推断。

**稳定编码与版本。** 目标新增 `source_input_rule_version=2`，不将现行未版本化算法自动称为 v2。v2 的 hash 输入以固定域 `oasis7-source-input-v2` 开头，随后按规范化 UTF-8 路径字节排序的去重记录编码；每条记录包含种类、源码根相对路径和原始文件字节的 SHA-256。字符串采用 UTF-8 字节长度前缀（u64 big-endian）加原始字节，digest 为固定 32 字节，记录数量亦为 u64 big-endian；种类固定为 `source-file`（闭包内实体文件）或 `input-declaration`（该模块规范化的精确依赖声明），不能拼接未转义分隔符。模块 manifest 相对路径与 target 作为同样长度前缀的头字段纳入，避免跨模块/目标混用。文本不归一换行，不纳入 cwd、mtime、绝对 checkout 路径、输入枚举顺序或输出目录。依赖边/输入声明用相同稳定规则纳入模块闭包；记录明细保留路径及内容 digest，便于解释差异。

`source_input_rule_version` 与输入明细必须随新 receipt/构建身份元数据输出，规则版本参与 source hash 的域和 build manifest 的绑定；builder、suite summary、identity sync/check 使用同一版本和输入函数。具体 receipt schema 的新增字段随实现同步更新所有 reader，不依赖忽略未知字段碰巧兼容；无效或未知版本 fail closed，不回落现行旧算法。工具链、canonicalizer、recipe/image 与 WASM 字节 hash 仍分别校验，source hash 不替代它们。

**旧证据不重新解释。** 缺少规则版本的 receipt 按原格式/原算法标为 legacy；它不是 v2 的完整输入证明。当前源码新鲜度校验或新 identity 生成要求 v2 时，legacy、版本不一致和源码摘要不一致分别显式拒绝，并给出按既有授权重新 canonical build 的指引，不能仅补 version 字段、重算 source hash 配旧 wasm，或绕过 source check。已发布历史 receipt/manifest/identity 保留原字节与原语义；历史验证若仍支持旧格式，只按明确的旧验证路径报告其覆盖不足，不自动撤销历史 activation，也不声称历史工件符合新闭包。新规则重建可能改变 source/build/identity，即使 wasm bytes 不变；更新 tracked manifest/identity、签名或发布仍需原授权，文档修改不触发重建或迁移历史。

**工程候选基线与冻结发布身份。** 当前源码的 rule2 freshness 使用显式 `candidate-build` 基线，与 Runtime 编译嵌入的历史 release identity 分开。`builtin_wasm_candidate_baseline.v1.json` descriptor 及三组 `source-rule2-candidate` hash/identity 由全部 37 个真实 canonical receipts 生成，完整核对同版本源码闭包、共享 BuildManifest、recipe/profile/target、独立 WASM 字节及精确模块集合。descriptor 严格绑定候选文件摘要、受信 main 已接受的当前 release 六文件原字节摘要及逐 module `generation_executions` 原始生成 ID（精确 37 成员）；该生成记录不要求后续 host 伪装同一执行 ID；未知版本/purpose、路径、模块、错配或缺失证据均拒绝。check/CI 不生成 expected baseline、不写身份；准备在 staging 全部验证后才原子形成可审查目录，人工评审后提升七个新增工程元数据文件。

Single-module source changes may use local-dev-only `--candidate-baseline-update-module <workspace-root> <metadata-dir> <module-id> <new-staging-dir>`. The updater accepts one exact known module with actual receipt4, metadata and WASM bytes, reusing full prepare/check validation of current source inputs, producer recipe and BuildManifest. Every preserved module must still match its current rule2 source evidence and identity. Changed shared recipes, another changed module, missing evidence or modified frozen release bytes reject without changing the original baseline. Only the selected candidate entry, hash and actual generation execution ID change; affected file digests are refreshed and a new staging directory appears atomically after validation. The updater does not synthesize preserved receipts or change CI checks, release identity or Runtime candidate rejection. A new module version may add distinct release identity/hash files for explicit bootstrap selection while the historical six files remain frozen; these additions still require actual release build evidence, existing installation authority and version activation. Engineering candidate evidence never replaces release evidence.

The default release sync/check paths still name the historical six files; default `sync-m1 --check` does not validate storage 0.2.0. Historical checks require their matching recorded source/recipe tree. The version-specific local command below uses the original actual execution image recorded for storage 0.2.0, and refuses an unavailable image instead of rebuilding or relabelling another image. Run the same command with `--check` to verify the new version's existing metadata; candidate freshness remains a separate receipt4 operation.

```bash
mkdir -p .tmp
printf '%s\n' m1.power.storage > .tmp/m1-storage-v0_2_0.ids.txt
storage_v2_image=sha256:5d95ded750fb6d16d8e8b87da687600af9e34cc52b7e1176ff68a3b01031a99f
OASIS7_WASM_SYNC_WRITE_ALLOW=local-dev \
OASIS7_WASM_BUILDER_IMAGE="$storage_v2_image" \
OASIS7_WASM_BUILDER_IMAGE_DIGEST="$storage_v2_image" \
OASIS7_WASM_BUILDER_AUTO_BUILD=0 \
./scripts/sync-m1-builtin-wasm-artifacts.sh \
  --module-ids-path .tmp/m1-storage-v0_2_0.ids.txt \
  --out-dir .tmp/m1-storage-v0_2_0 \
  --hash-path crates/oasis7_runtime/src/world/artifacts/m1_storage_power_v0_2_0.sha256 \
  --identity-path crates/oasis7_runtime/src/world/artifacts/m1_storage_power_v0_2_0.identity.json
```

manual/release sync 默认仍使用原发布路径，Runtime bootstrap include、受信 main 已接受的当前六个 hash/identity 文件、原版本身份/签名与 activation 验证职责保持原样；必要主线集成若含独立已验收的 release 更新，仅同步主线原 bytes 的冻结 pin，不由 candidate 生成器重建或改写，历史版本仍按原记录保留；这里不变的范围不包括无条件接纳历史 summary/report 为当前 gate 或新 proof assembly 输入；candidate CI 同时验证这些文件的冻结摘要及 legacy reader 兼容。

candidate summary 显式携带 purpose/baseline digest，所有消费者拒绝 unknown/mixed，不能把工程构建证据升级为发布授权。 Release/Mainnet 的当前源码同步子门禁同样采用该工程freshness协议，并额外检查实际WASM字节符合Runtime现有active版本权威；join显式拒绝将其报告称为release identity生成或历史重建。六legacy冻结完整性与原core的current/legacy Runtime lookup分别保留；历史release复验仍须使用匹配的原材料。CI 只显式选择 candidate 模式，保持全部 freshness 与跨宿主证据要求；缺少真实宿主仍是 pending。新 baseline 不是 governing version 或 activation，旧签名不移植；生产采用新身份仍须另行授权的新完整 manifest/version、签名与治理发布。

**Candidate-only 镜像身份。** 显式 `--candidate-build` 复用既有 wrapper、Suite 与共享 BuildManifest：从实际 Dockerfile、`.dockerignore`、入口脚本、固定构建参数、独立 `docker/wasm-builder` workspace/lock 及三个本地 producer 包（`oasis7_wasm_builder_launcher`、`wasm_build_suite`、`oasis7_wasm_build`）的内容记录计算 `producer-content` recipe v1。必须由该独立 manifest 的 Cargo metadata 核对真实本地可达集合恰为这三个包，缺失或过期锁文件及未支持的 include/config/build 输入均拒绝；不能只用文件名白名单声称闭包完整。固定 arguments 显式包含 `GUEST_CARGO_BUILD_JOBS=2`，candidate wrapper 实际传入容器环境 `CARGO_BUILD_JOBS=2`，不继承 host jobs 值，Suite 的 candidate producer 入口也核对实际环境精确为 2，缺失/不同值拒绝；这是 guest 构建并发策略，不能冒称限制 Dockerfile 内 native producer 安装阶段。recipe 是所声明 producer 内容与指令的摘要，不是 OCI/image bytes 摘要；可变 FROM/apt 输入仍由真实 execution image ID 区分，不能把旧配置 pin `f353…` 改称内容 hash。

实际 Dockerfile 以固定 COPY 清单保留独立 `docker/wasm-builder/Cargo.toml`、`Cargo.lock` 与 launcher 源码、`wasm_build_suite` 和 `oasis7_wasm_build` 的完整源码、wrapper 及共享 mold installer，在 `/opt/oasis7` 通过 `cargo install --locked --path /opt/oasis7/docker/wasm-builder` 安装 Suite，最后切到 `/workspace`。launcher 复用 Suite 的同一 CLI；producer manifest 自包含，独立工作区不消费仓库根 Cargo.toml/Cargo.lock，也不复制无关业务/vendor 清单或生成 metadata-only target。调整 producer 依赖时维护该独立锁文件，根工作区继续保留原 crate 的本地开发与测试入口。root `.cargo` 不复制进 image，Suite 在 producer metadata 的 `/opt/oasis7` 工作目录核对并拒绝映像根 Cargo config；新增 COPY/ADD、未知 RUN/ENV、Dockerfile parser directive（syntax/escape/check）或工作目录形态须先显式支持，不能继承 guest config。

单模块 wrapper 自己用原 Dockerfile/固定 args 构建任务 tag、用每次独占 `--iidfile` 捕获该次 build 的 immutable ID，再 inspect 该 ID 核对 recipe labels/amd64/ID 并运行同一 ID；任务 tag 的并发 retag 不得改变该次执行选择；不覆盖普通 builder tag，不允许环境变量伪造 normal ref/digest；candidate output/staging 在 mkdir/mktemp/write 前逐祖先拒绝 symlink 与非目录，不能靠 lexical root 前缀把写入导向其他目录。

Suite 独立复核映像内 `/opt/oasis7` producer records；Dockerfile/ignore 未复制入映像时只如实保留 wrapper provenance，不能提升为独立密码学证明。构建前后 recipe 比较只检测普通变化，不宣称原子 snapshot。生成 baseline 位于 Runtime artifacts，输出/target 不属于这三个 producer 包的输入闭包，不形成自身 hash 递归；新本地依赖或未知外部输入形式须显式升级规则。

**批量构建的镜像与空间生命周期。** 一次 candidate 批量调用固定一个实际 immutable image ID。镜像不存在时只构建一次；已有镜像须通过同一 recipe、平台、labels、精确 ENTRYPOINT 和 producer 环境核验，不能接受 caller 指定的任意镜像或 evidence。批次用自身创建且不运行的 container 保持该镜像引用，结束时仅回收自身租约。每个模块仍独立创建空 Cargo/TMP 目录、执行映像内 producer 验证，并在运行前后核对当前 recipe；批次失败必须返回失败，不得以局部或既有 receipt 标记整批成功或自动提升 baseline；已完成模块的真实输出可保留，复用仍须逐项通过当前 freshness、recipe 与原件校验。

镜像构建输入仅保留独立 builder workspace/lock、实际 producer 源码闭包与上述固定构建输入，不因根业务 Cargo 清单、锁文件或业务实现变化重建 producer。Rust 工具链权限在其安装层处理；工具安装的临时 target 与下载缓存须在同一层结束前回收，不能依靠后续删除层隐藏空间占用，也不在最后一层递归修改已安装工具链。优化后的镜像仍须支持非 root guest，保留完整 producer 内容验证和 canonical receipt 合同。空间验收比较实际 Docker history、镜像字节数及批次 build 次数，mock 不代替真实双模块构建。

candidate receipt4/metadata 显式携带 purpose、manifest3、`builder_recipe`（版本、种类、内容 hash/args/records）与 `builder_execution`（版本、实际 ref/ID、platform），拒绝与旧 `builder_image_*` 字段混配。manifest3 只绑定同规则 recipe 与既有 tooling/source-rule 输入，实际 execution selector/ID 独立逐 receipt/metadata 核对并保留；跨宿主可报告不同 execution IDs，只比较 recipe/source/build/WASM 一致，不冒称 image 字节相同或发布通过。旧 release receipt3/BuildManifest 序列化及黄金 hash 不变；legacy 没有的 execution ID 不补造。candidate descriptor/summary/bundle/report 同步版本与 purpose，unknown/mixed 拒绝；node flow 与 direct proof packager 都拒绝 candidate/unknown 发布证据，旧六文件、Runtime 默认 include、原版本身份/签名及 activation 验证职责不变。当前 evidence assembly 需要显式 purpose-bound 输入，不能外推成所有历史 CLI envelope 兼容。

**Envelope 兼容边界。** per-runner summary、bundle 与 canonical proof summary 仍标 schema1；聚合 report 原本没有 schema_version。缺少 `purpose` 和 `baseline_sha256` 两者的旧 schema1 envelope（或无 schema 的历史 report）明确分类为 `legacy-envelope/current-freshness-unverified`，原 bytes 保留，当前 freshness gate 和新 proof assembly 拒绝，不能仅补字段当作新规则通过。只缺一个字段、已出现但值无效、unknown purpose 或 mixed 证据仍按 malformed/unknown 拒绝，不走 legacy 通行。当前 release envelope 显式为 `release-build` 且 baseline digest 为空；candidate 为 `candidate-build` 且绑定 descriptor digest；二者仍各自核验 source/build/WASM 规则。这里不新增隐式旧 summary 接纳或自动迁移模式；已归档原 proof 的原版本 replay 接收路径不经此 CLI 重新装配，原始 proof/request/manifest 映射保留，Runtime 历史 identity 兼容不能泛称所有旧 evidence consumer 已验证。

**实现与使用边界。** [共享 hasher](../../../crates/oasis7_wasm_build/src/source_inputs.rs) 提供 `compute_source_inputs` 与 `validate_source_evidence`；22 个 M4 wrapper 在各自 `Cargo.toml` 的 `[package.metadata.oasis7_source_inputs]` 声明实际模板边，由同一 Cargo metadata 路径读取。字段为 `rule_version=2`、`includes=[{from,to}]` 与 `build_inputs={源码根相对Cargo build脚本路径:[精确数据路径]}`；路径相对于 Cargo 本地包与全部已确认 owning workspace 的共同源码根，内容输入则按上文实际构建及继承关系选择。边和列表排序去重，以 `oasis7-source-input-declaration-v2`、u64 BE 记录数及长度前缀的种类/from/to 字符串摘要；种类为 `include-edge`、`build-script` 或 `build-input`，脚本声明的 to 为空。声明记录使用所在 Cargo.toml 的路径及 `input-declaration` 种类；该 manifest 原字节仍独立作为 `source-file` 输入，因此修改 manifest 文本是实际源码变化，不等于枚举顺序变化。空声明不隐含包外输入许可。包内固定根文件仍全部取内容摘要；Rust 输入从 Cargo target 与静态 module/include 图核对，`include_str!`/`include_bytes!` 数据不当 Rust 源码解析。

workspace 隔离回归在临时副本保留真实 builtin module 的独立 workspace、SDK manifest 与 M4 模板声明，只修改外部仓库根 Cargo.toml 的注释或无关业务配置，比较 source inputs、相对路径和 hash 均不变；实际 SDK/模板输入变化仍改变 hash。真实继承配置、模块实际构建 workspace 的 profile/patch 及适用 lockfile 变化继续使身份变化或明确拒绝；继承语法、无关 metadata/注释与迁移目录后的稳定标签沿既有共享 hasher 测试验证。

当前 lane 使用 Rust token/语法解析接受字面量 include。标准无外部文件输入宏与 SDK export 的有界集合受检查，未知宏、嵌套输入宏、环境路径与 `#[path]` 不支持。build 脚本只支持明确声明的字面量、完全限定 `std::fs` 文件读取及受检查的日志/assert 表达式；imports、extern crate、local module、build dependencies、任意辅助调用、其他方法、未知宏或生成输出不属于该 lane，不以同名 `fs`/日志别名假定标准库行为。文件读取相对于 Cargo build script 的 package 工作目录，整个 literal include 图的读取汇总到该脚本的声明；遍历身份包含脚本上下文，同一 helper 的普通库访问不能覆盖 build 检查，不同 package 脚本也分别核对。没有外部读取仍须显式声明空列表。路径解析在消去 `..` 前拒绝 symlink/非目录组件，manifest 原始路径也核对 source-root 内的祖先路径。新增支持形式须扩充同一规则实现与回归，不能省略检查后继续生成 receipt。

源码可达依赖中的 procedural macro target 仅支持当前 SDK 使用、来自 crates.io 的 `serde_derive`，以及维护版 CBOR 经 half 引入的精确 `zerocopy-derive` 0.8.56/0.8.63（已审计生产宏只处理 AST，Cargo 校验已纳入源码身份的 lockfile checksum）；本地或未知来源/种类拒绝，不扫描无关 workspace member。标准/serde attribute 和 derive 使用有界集合，`cfg_attr` 中隐藏的 path/include/env 与未知生成属性同样拒绝。macro_rules 的嵌套输入、未知宏调用和 path 属性不能因未展开而漏过。build stdout 只支持无插值的普通静态诊断，任何 Cargo 指令（包括 linker search/lib/arg/flags、response file 或未知生成指令）以及动态 stdout 都标为 unsupported；stderr 日志表达式仍受相同文件读取检查。此限制不解析任意宏或 linker 输入，也不宣称支持这些未覆盖的构建形式。

标准宏、serde_json 与本地 SDK export 的已知绑定不能被仅有相同末端名字的宏、依赖 alias 或 module/import shadow 替代；宏 token 中生成 module/import 的形式同样不在支持集合。包内白名单根目录自身及其递归 entry 都在枚举前拒绝 symlink。

[suite](../../../tools/wasm_build_suite/src/lib.rs) 在构建前核对闭包，构建后复核相同明细，并输出 receipt schema 3 与规则 2；这可检出普通构建期输入变化，不是原子源码快照或对改后又改回的完全证明。[identity sync](../../../crates/oasis7_distfs/src/bin/sync_builtin_wasm_identity.rs) 新生成 schema 2，每项保留规则与输入明细；summary producer/reader 同样要求规则 2。Runtime binary identity reader 显式区分 legacy/schema 1 与 schema 2，拒绝未知 schema/rule、混配字段及不合法输入明细；它不在 Runtime 重算源码，也不以格式识别替代原 core identity/signature/WASM 校验。旧 receipt 与 tracked identity 不自动改写，显式新构建及既有发布授权仍是迁移前提。独立 WASM hash 校验保留，不据此宣称任意二进制替换或签名绕过。

`BuildManifest` 与其 hash 函数同样由共享 build library 维护；producer 与 freshness consumer 用同一结构绑定规则版本、profile、target、toolchain、build-std、determinism guard、canonicalizer、container/image 与 suite 版本。consumer 重算并比较该 hash，不仅检查各 module 之间相等；旧 build hash 不能通过仅补 schema/rule/source 明细继续使用。这是输入绑定检查，不独立证明编译确已发生或授予发布签名。

实现验收逐项要求：factory/product/recipe 模板分别单独变化使所有实际依赖模块失效，不相关模块稳定；合法传递 include/声明的 build 输入变化可检出，越界、丢失、未声明和不支持形态拒绝；重复计算、输入顺序及 cwd 改变不改变摘要；suite/producer/consumer 的同版本向量完全一致；缺版本、未知版本、旧 receipt 配新源码和只补字段均拒绝新规则身份生成。保留现有依赖/workspace/lockfile 与独立 WASM hash 回归；候选构建、跨宿主及版本迁移结果记录在适用 PR/发布证据，不用算法回归代签历史工件迁移或跨宿主发布验收。

<a id="build-publish-hash-contract"></a>
### 单 canonical 发布 hash

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节下述局部范围，完整产品义务与未证明边界不变。

具体流程、字段和原约束见 [原详细设计](#build-manifest-detail)。不证明治理激活、签名或历史工件长期可用。

单 `linux-x86_64=<sha256>` 表示 canonical container 发布 hash，不要求宿主为 Linux；本地默认与 CI 不得擅写 tracked manifest/identity。三套模块与 identity 对账不能仅验 m1 代签所有适用集合。

<a id="build-cross-host-contract"></a>
### 跨宿主 summary 与候选证据

Trace refs: O7-REQ-cf672e18-ed16-42a3-9338-ab7b965ac607；[REQ-DWE-001](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-001)。仅承接本节下述局部范围，完整产品义务与未证明边界不变。

具体流程、字段和原约束见 [原详细设计](#build-cross-host-detail)。跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。

同 source/image/tooling 的实际 Linux 与 Docker-capable Darwin 结果按原 100% 一致目标核对；receipt_evidence_consistent 只证明输入报告的一致性，不补足独立镜像字节证明。历史 run 28297899706 只属于其原候选，不能填当前缺失的 Darwin 证据。

<a id="build-source-policy-contract"></a>
### 生产 source compile 边界

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节下述局部范围，完整产品义务与未证明边界不变。

具体流程、字段和原约束见 [原详细设计](#build-source-detail)。未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。

生产默认关闭 Action::CompileModuleArtifactFromSource 的目标保留；外部 Docker builder 方案与 dev/test 明确 opt-in 的源码包路径分开。dev/test 路径/大小/timeout guardrail 不等于生产 sandbox 或发布授权。

<a id="build-release-policy-contract"></a>
### 生产 release policy 与授权

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节下述局部范围，完整产品义务与未证明边界不变。

具体流程、字段和原约束见 [原详细设计](#build-policy-detail)。未重新核实全部生产入口、签名/最终性或发布状态。

原 production 四项 false 与入口自动绑定、status/evidence 输出的要求全部保留；不要把 ReleaseSecurityPolicy::default() 误写为 hardened。必须核真实入口有效配置和拒绝行为，source compile-off 不等于 materializer compile fallback-off。

<a id="build-node-proof-contract"></a>
### Node-side proof assembly

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节下述局部范围，完整产品义务与未证明边界不变。

具体流程、字段和原约束见 [原详细设计](#build-proof-detail)。仅验证设计；本次没有运行 proof assembly、签名、提交或共识验证。

CI summaries/report 仅作为输入材料；node canonicalize 去掉时间、路径等非语义字段后，生成 proof_inputs，再 package/submit。proof bytes/hash、issuer epoch/stake/min-independent-signers 与 canonical finality 仍由 release receiver 独立验证，receipt 不产生正式提交或激活。

<a id="build-env-contract"></a>
### Operator env 命名

产品适用性：N/A；reason=运行入口命名自身不独立定义世界执行或发布权限；scope=OASIS7_WASM与OASIS7_BUILTIN_WASM前缀的接口统一；不代签工件身份。

具体流程、字段和原约束见 [原详细设计](#build-wrapper-detail)。命名检查不证明构建、可用性或发布权限。

构建 wrapper/suite/sync/summary/Dockerfile 的 OASIS7_WASM_* 与 runtime materializer/release 的 OASIS7_BUILTIN_WASM_* 分别核验；名字迁移不得悄悄改变参数、权限、默认值或 fallback 语义。

<a id="build-materialization-contract"></a>
### Builtin materialization 与 binary 消费

Trace refs: O7-REQ-229af15b-05ad-4a1b-85f4-f7baf15f10bc；[REQ-DWE-004](../../product/world-infrastructure/deterministic-world-execution.prd.md#req-dwe-004)。仅承接本节下述局部范围，完整产品义务与未证明边界不变。

具体流程、字段和原约束见 [原详细设计](#build-materialization-detail)。hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。

远程候选必须验证实际 bytes/hash；本地 compile/cache 兼容行为仍按现行 materializer，不能声称所有获取成功都命中 canonical manifest。materializer 本身不验证 identity/receipt/release policy；外围 artifact selection、identity 和授权不可省略。

## 7. 状态、事务与持久化

requested/container_started/built/receipted 是构建过程，不是世界提交。receipt、manifest 与 identity 分别保存构建材料和绑定；CI artifact 受 retention 管理，不保证长期可用。失败或输入变化必须重新核对；本次未增加跨文件原子落盘、crash recovery 或并发发布保证。历史已确认工件不得因新构建被改写成另一版本；世界恢复与事务由 runtime 拥有。

## 8. 部署、安全与运行约束

Docker daemon 只属于受控 builder 或开发主机，普通 runtime binary consumer 不以 Docker 为执行共识前提。私钥、发布证书和签名分片不进入镜像、日志或 receipt。Docker Desktop/engine 版本只作诊断；实际 receipt、hash、production policy 与 trust 检查分别成立，不以本地签名或缓存绕过。无真实环境则保留未证明，不调整安全政策以迁就当前实现。

## 9. 质量与容量

质量阈值沿配对 PRD NFR-WDBP-1..7：100% canonical hash 一致、单次日志可定位、单 canonical hash 空间、默认不写 tracked 清单、runtime 无 Docker 前提、缺 Darwin 机器可读 pending、production effective policy 可自动验证。每项在下表绑定其真实输入、环境与 oracle；本次没有测量跨宿主可复现率、构建耗时或运行资源预算，不新造性能承诺。

## 10. 兼容、迁移与回滚

原多 token 读兼容、单 canonical token 写迁移与 M0..M5 设计保留；不把历史计划重启为当前排期。旧 receipt/manifest、历史 artifact 与 interface 原版本不被本次编辑替换。回滚构建工具不能撤销已治理激活的世界事实；缺少可信工件或证据时停止发布，不恢复 host-keyed 发布 hash 兜底。

## 11. 验证设计与可追溯性

下表是逐义务验证计划，全部技术执行均未在本次运行。实际执行必须记录同一 candidate/source、配置、模块集合、host/container identity、命令/退出码及输出材料；required 局部 fixture、Linux stable、full 跨宿主和正式 node release proof 分开。scope planner 只验证路径选择与模块范围，不证明 Docker、构建输出、production policy 或 node proof。产品组合沿 [QA 层级](../../testing/prd.md#qa-infrastructure-tier-boundaries)与 [QA 设计](../../testing/design.md) 的「QA infrastructure evidence method」节；不改原 tier。

进一步进入世界组合证据时，原 exact source/integration/tested tree、execution/protocol/test-contract、world branch/window 的一致性要求仍由 [DC5 接收器](../../testing/longrun/game-world-state-sync-commit-closure-2026-06-26.design.md#sr2-dc5-attachment)及其 [schema](../../testing/schemas/world-execution-state-sync-attachment.schema.json)拥有；构建局部结果不裁剪 SC9/DC5 原有 full、provider 或 headed 义务。

### 11.1 验证映射表

| 上游 requirement / product AC / professional acceptance（path#fragment） | 本设计条款（path#anchor） | 独立 obligation 与适用条件 | 准确验证方法、test/manual source 或 ID、scenario/layer、candidate/environment 要求或选择规则 | evidence target | 未证明范围 |
| --- | --- | --- | --- | --- | --- |
| [SC-1](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-1) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | SC-1: 同一 commit 在 macOS 与 Linux 上通过同一 pinned Docker builder image 构建时，得到的 canonical packaged wasm hash 一致率为 `100%`。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [SC-2](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-2) | [单 canonical 发布 hash](#build-publish-hash-contract) | SC-2: 发布级模块工件只产生一个 canonical publish hash，来源固定为 `linux-x86_64` 容器构建；宿主平台不再写入独立发布 hash。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；对同候选适用 m1/m4/m5 执行既有 sync --check，核对 --check 前后 tracked manifest/identity 未被改写、每个发布 manifest 仅有 linux-x86_64 token，并比对实际 packaged wasm、receipt 和 identity；`../../../scripts/ci-verify-m1-wasm-summaries.py` 核对 module_hashes/manifest_platform_hashes/receipt_evidence。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 不证明治理激活、签名或历史工件长期可用。 本次未运行。 |
| [SC-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-3) | [版本化源码输入](#build-source-input-rule) | 三类模板/传递输入、顺序/cwd、越界/未知版本/legacy 负例 | [回归方法](../../../testing-manual.md#regression-oracle)；共享 hasher 测试入口 `../../../crates/oasis7_wasm_build/src/lib.rs`、suite 与 sync 的同版本向量及主条款所列待补回归 | 实际输入记录、规则版本、摘要与拒绝结果 | planned；静态核对不代签重建、跨宿主或历史迁移 |
| [SC-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-3) | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | SC-3: build receipt 必须能追溯 `builder_image_ref + builder_image_digest + container_platform + source_hash(含模块本地 path 依赖闭包) + build_manifest_hash + wasm_hash + canonicalizer_version`。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；`../../../tools/wasm_build_suite/src/lib.rs` 的 source_hash_tracks_local_path_dependency_changes、canonicalize_wasm_bytes_drops_all_custom_sections；`../../../crates/oasis7_wasm_build/src/lib.rs` 的 source_hash_changes_when_workspace_ancestor_lockfile_changes；同候选核对真实 receipt、输入与输出 hash，不用 fixture 代签真实工件。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 本次未运行。 |
| [SC-4](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-4) | [Builtin materialization 与 binary 消费](#build-materialization-contract) | SC-4: runtime 与节点执行路径默认只接受 Docker canonical build 产生的 wasm binary 与其 identity/release evidence，不要求节点重新编译源码。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；按 `../../p2p/consensus/builtin-wasm-identity-consensus.design.md#builtin-identity-contract` 核对 source/build/identity 与实际 wasm hash；读取 `../../../crates/oasis7_wasm_materializer/src/lib.rs` 的 fetch/compile/cache 分支并在同候选验证远程错 hash 拒绝与本地 fallback；identity 与 release authority 另验。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 本次未运行。 |
| [SC-5](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-5) | [生产 source compile 边界](#build-source-policy-contract) | SC-5: `ModuleSourcePackage` 的生产发布路径不得继续依赖 runtime 进程在宿主机直接编译；必须迁移到同一 Docker builder 或显式 gated 为 dev/test only。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；在同候选 production 入口检查 effective ReleaseSecurityPolicy 并提交源码编译 action，要求拒绝；dev/test 显式放宽另测；`../../../crates/oasis7_runtime/src/world/mod.rs` 的 production_hardened 与 `../../../crates/oasis7_runtime/src/module_source_compiler.rs` 仅提供静态定位。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 本次未运行。 |
| [SC-6](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-6) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | SC-6: 发布候选要宣称“跨宿主 determinism 已收口”时，必须归档至少一条 `linux-x86_64` 与一条 Docker-capable `darwin-arm64` 的 canonical summary / release evidence；Linux-only gate 只能代表稳定基线，不能代表跨宿主 closure。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [SC-7](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-7) | [生产 release policy 与授权](#build-release-policy-contract) | SC-7: 生产 runtime / node 入口必须默认关闭 builtin manifest fallback、本地 identity hash 签名、本地 finality signing 与 runtime source compile，保证 binary-only policy 是生产默认行为而不是测试显式开关。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；依原详细设计 §5.9 在真实 production/candidate 入口读取四个 effective policy 布尔值、验证应拒绝的 action/签名/fallback；`../../../crates/oasis7_runtime/src/world/mod.rs` 与 `../../../crates/oasis7_runtime/src/world/release_manifest.rs` 静态核对，不用构造器存在替代全部入口绑定。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未重新核实全部生产入口、签名/最终性或发布状态。 本次未运行。 |
| [SC-8](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-8) | [Node-side proof assembly](#build-node-proof-contract) | SC-8: 跨宿主 Docker release evidence 必须可被包装成 node-side attestation proof payload，并进入 `ModuleReleaseSubmitAttestation.proof_cid`；仅存在于 CI artifact 的 report 不能单独视为生产 closure。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；按原详细设计 §5.8.5 的 module-release-node-attestation-flow.sh 生成 canonical proof_inputs/release_evidence_summary.json，再 package proof_payload.json / submit_request.json；固定同候选真实 summaries，检查缺失/错配 proof_cid 拒绝；`../module/online-module-release-legality-closure-2026-03-08.design.md#sr2-release-trust` 独立接收。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 仅验证设计；本次没有运行 proof assembly、签名、提交或共识验证。 本次未运行。 |
| [SC-9](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-sc-9) | [Operator env 命名](#build-env-contract) | SC-9: Docker-first canonical build 链路的 operator env key 必须统一到 `OASIS7_WASM_*` 当前入口；不得再保留任何旧品牌前缀作为有效运行入口，避免 host wrapper、builder image、sync/check 与 build receipt 采集口径分叉。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；静态检查 wrapper、build suite、Dockerfile 的 OASIS7_WASM_* 读写；逐 sync/summary 入口核对旧前缀拒绝；`../../../crates/oasis7_wasm_materializer/src/lib.rs` 的 builtin_wasm_env_non_empty_reads_oasis7_prefix / rejects_removed_old_brand_prefix 仅对应 OASIS7_BUILTIN_WASM_*。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 命名检查不证明构建、可用性或发布权限。 本次未运行。 |
| [PRD-WORLD_RUNTIME-020](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-020) | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | PRD-WORLD_RUNTIME-020: As a `wasm_platform_engineer`, I want publishable WASM to be built only inside a pinned Docker builder image, so that host platform differences stop influencing release hashes. | `../../../scripts/build-wasm-module.sh`、`../../../docker/wasm-builder/Dockerfile` 与 [wrapper fake-Docker 回归](../../../scripts/tests/build-wasm-module.test.sh)：检查缺 Docker、缺镜像、自定义镜像不匹配拒绝、retag 后仍使用选中 image ID；真实构建另在同候选 Docker 环境验证；核对 toolchain/rust-src/target/canonicalizer 版本及 build_manifest_hash 输入，失败日志在一次执行内包含 module/image/expected/actual 或容器入口原因。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 本次未运行。 |
| [PRD-WORLD_RUNTIME-021](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-021) | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | PRD-WORLD_RUNTIME-021: As a 发布节点运营者, I want each artifact to carry a build receipt that binds builder image digest, source hash, build manifest hash, and canonical wasm hash, so that social verification no longer depends on “which laptop built it”. | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；`../../../tools/wasm_build_suite/src/lib.rs` 的 source_hash_tracks_local_path_dependency_changes、canonicalize_wasm_bytes_drops_all_custom_sections；`../../../crates/oasis7_wasm_build/src/lib.rs` 的 source_hash_changes_when_workspace_ancestor_lockfile_changes；同候选核对真实 receipt、输入与输出 hash，不用 fixture 代签真实工件。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 本次未运行。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | [Builtin materialization 与 binary 消费](#build-materialization-contract) | PRD-WORLD_RUNTIME-022: As a `runtime_engineer` / `qa_engineer`, I want runtime to consume only Docker-canonical binaries and CI to compare Docker outputs across hosts, so that drift is blocked before execution. | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；按 `../../p2p/consensus/builtin-wasm-identity-consensus.design.md#builtin-identity-contract` 核对 source/build/identity 与实际 wasm hash；读取 `../../../crates/oasis7_wasm_materializer/src/lib.rs` 的 fetch/compile/cache 分支并在同候选验证远程错 hash 拒绝与本地 fallback；identity 与 release authority 另验。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 本次未运行。 |
| [AC-1](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-1) | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | AC-1 (PRD-WORLD_RUNTIME-020): 必须新增并固定一份 WASM builder Docker image，镜像引用必须以 digest pin；所有 publishable wasm 构建都通过 `docker run` 进入该镜像。 | `../../../scripts/build-wasm-module.sh`、`../../../docker/wasm-builder/Dockerfile` 与 [wrapper fake-Docker 回归](../../../scripts/tests/build-wasm-module.test.sh)：检查缺 Docker、缺镜像、自定义镜像不匹配拒绝、retag 后仍使用选中 image ID；真实构建另在同候选 Docker 环境验证；核对 toolchain/rust-src/target/canonicalizer 版本及 build_manifest_hash 输入，失败日志在一次执行内包含 module/image/expected/actual 或容器入口原因。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 本次未运行。 |
| [AC-2](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-2) | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | AC-2 (PRD-WORLD_RUNTIME-020): builder image 必须封装 Rust toolchain、`rust-src`、`wasm32-unknown-unknown` 目标、linker/canonicalizer 所需依赖，并把这些版本信息收敛到 `build_manifest_hash`。 | `../../../scripts/build-wasm-module.sh`、`../../../docker/wasm-builder/Dockerfile` 与 [wrapper fake-Docker 回归](../../../scripts/tests/build-wasm-module.test.sh)：检查缺 Docker、缺镜像、自定义镜像不匹配拒绝、retag 后仍使用选中 image ID；真实构建另在同候选 Docker 环境验证；核对 toolchain/rust-src/target/canonicalizer 版本及 build_manifest_hash 输入，失败日志在一次执行内包含 module/image/expected/actual 或容器入口原因。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 本次未运行。 |
| [AC-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-3) | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | AC-3 (PRD-WORLD_RUNTIME-020): `scripts/build-wasm-module.sh` 的 canonical path 必须改为 Docker wrapper；publishable 构建不再保留 host-native cargo fallback。 | `../../../scripts/build-wasm-module.sh`、`../../../docker/wasm-builder/Dockerfile` 与 [wrapper fake-Docker 回归](../../../scripts/tests/build-wasm-module.test.sh)：检查缺 Docker、缺镜像、自定义镜像不匹配拒绝、retag 后仍使用选中 image ID；真实构建另在同候选 Docker 环境验证；核对 toolchain/rust-src/target/canonicalizer 版本及 build_manifest_hash 输入，失败日志在一次执行内包含 module/image/expected/actual 或容器入口原因。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 本次未运行。 |
| [AC-4](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-4) | [单 canonical 发布 hash](#build-publish-hash-contract) | AC-4 (PRD-WORLD_RUNTIME-021): 发布级 hash manifest 目标态只允许写入单个 canonical token：`linux-x86_64=<sha256>`；`darwin-arm64` 不再作为发布 hash 来源。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；对同候选适用 m1/m4/m5 执行既有 sync --check，核对 --check 前后 tracked manifest/identity 未被改写、每个发布 manifest 仅有 linux-x86_64 token，并比对实际 packaged wasm、receipt 和 identity；`../../../scripts/ci-verify-m1-wasm-summaries.py` 核对 module_hashes/manifest_platform_hashes/receipt_evidence。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 不证明治理激活、签名或历史工件长期可用。 本次未运行。 |
| [AC-5](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-5) | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | AC-5 (PRD-WORLD_RUNTIME-021): build receipt 至少绑定 `builder_image_digest + container_platform + source_hash(含本地 path 依赖闭包) + build_manifest_hash + wasm_hash + canonicalizer_version`，并进入 identity/release evidence。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；`../../../tools/wasm_build_suite/src/lib.rs` 的 source_hash_tracks_local_path_dependency_changes、canonicalize_wasm_bytes_drops_all_custom_sections；`../../../crates/oasis7_wasm_build/src/lib.rs` 的 source_hash_changes_when_workspace_ancestor_lockfile_changes；同候选核对真实 receipt、输入与输出 hash，不用 fixture 代签真实工件。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 本次未运行。 |
| [AC-6](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-6) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | AC-6 (PRD-WORLD_RUNTIME-022): multi-runner CI 必须比较“相同 Docker builder 在不同宿主上产出的 canonical hash”，而不是继续比较 host-native cargo 输出。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [AC-7](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-7) | [Builtin materialization 与 binary 消费](#build-materialization-contract) | AC-7 (PRD-WORLD_RUNTIME-022): runtime 与节点执行路径默认只接受 canonical Docker build 产物；节点不通过重新编译源码参与执行合法性判断。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；按 `../../p2p/consensus/builtin-wasm-identity-consensus.design.md#builtin-identity-contract` 核对 source/build/identity 与实际 wasm hash；读取 `../../../crates/oasis7_wasm_materializer/src/lib.rs` 的 fetch/compile/cache 分支并在同候选验证远程错 hash 拒绝与本地 fallback；identity 与 release authority 另验。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 本次未运行。 |
| [AC-8](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-8) | [生产 source compile 边界](#build-source-policy-contract) | AC-8 (PRD-WORLD_RUNTIME-022): `compile_module_artifact_from_source` 的生产路径必须迁移到外部 Docker builder 或直接禁用；runtime 进程内 host 直编只允许在 dev/test 模式下显式开启。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；在同候选 production 入口检查 effective ReleaseSecurityPolicy 并提交源码编译 action，要求拒绝；dev/test 显式放宽另测；`../../../crates/oasis7_runtime/src/world/mod.rs` 的 production_hardened 与 `../../../crates/oasis7_runtime/src/module_source_compiler.rs` 仅提供静态定位。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 本次未运行。 |
| [AC-9](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-9) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | AC-9 (PRD-WORLD_RUNTIME-021/022): 若 GitHub-hosted CI 因 runner 能力不足只能保留 Linux-only stable gate，PRD / project / evidence 报告必须把跨宿主 evidence 标记为 pending，直到导入 Docker-capable macOS summary 为止。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [AC-10](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-10) | [生产 release policy 与授权](#build-release-policy-contract) | AC-10 (PRD-WORLD_RUNTIME-022): production 运行入口必须提供 release security policy 绑定证据，证明 fallback / 本地签名 / runtime source compile 默认关闭；仅在测试里调用 `enable_production_release_policy()` 不足以视为完成。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；依原详细设计 §5.9 在真实 production/candidate 入口读取四个 effective policy 布尔值、验证应拒绝的 action/签名/fallback；`../../../crates/oasis7_runtime/src/world/mod.rs` 与 `../../../crates/oasis7_runtime/src/world/release_manifest.rs` 静态核对，不用构造器存在替代全部入口绑定。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未重新核实全部生产入口、签名/最终性或发布状态。 本次未运行。 |
| [AC-11](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-11) | [Node-side proof assembly](#build-node-proof-contract) | AC-11 (PRD-WORLD_RUNTIME-021/022): release evidence 除了 CI/report 汇总外，还必须存在 node-side proof payload 打包与 attestation submit 入口，使 `builder_image_digest/container_platform/canonicalizer_version` 可作为发布节点提交的正式证明字段进入共识链路。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；按原详细设计 §5.8.5 的 module-release-node-attestation-flow.sh 生成 canonical proof_inputs/release_evidence_summary.json，再 package proof_payload.json / submit_request.json；固定同候选真实 summaries，检查缺失/错配 proof_cid 拒绝；`../module/online-module-release-legality-closure-2026-03-08.design.md#sr2-release-trust` 独立接收。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 仅验证设计；本次没有运行 proof assembly、签名、提交或共识验证。 本次未运行。 |
| [AC-12](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-12) | [Operator env 命名](#build-env-contract) | AC-12 (PRD-WORLD_RUNTIME-020/021): `scripts/build-wasm-module.sh`、`scripts/sync-m1-builtin-wasm-artifacts.sh`、`scripts/ci-m1-wasm-summary.sh`、`tools/wasm_build_suite` 与 `docker/wasm-builder/Dockerfile` 必须只写入或读取 `OASIS7_WASM_*`；wrapper usage、错误提示、容器注入 env 与 build receipt 元数据采集不得再接受任何旧品牌前缀作为有效运行入口。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；静态检查 wrapper、build suite、Dockerfile 的 OASIS7_WASM_* 读写；逐 sync/summary 入口核对旧前缀拒绝；`../../../crates/oasis7_wasm_materializer/src/lib.rs` 的 builtin_wasm_env_non_empty_reads_oasis7_prefix / rejects_removed_old_brand_prefix 仅对应 OASIS7_BUILTIN_WASM_*。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 命名检查不证明构建、可用性或发布权限。 本次未运行。 |
| [AC-13](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-ac-13) | [Operator env 命名](#build-env-contract) | AC-13 (PRD-WORLD_RUNTIME-021/022): builtin wasm materializer、release manifest fallback 与 DistFS root override 的 runtime env key 必须只读取 `OASIS7_BUILTIN_WASM_*`；Docker-first build 已完成品牌迁移后，runtime 取件/抓取/编译 fallback 不得继续接受任何旧品牌前缀作为有效运行入口。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；静态检查 wrapper、build suite、Dockerfile 的 OASIS7_WASM_* 读写；逐 sync/summary 入口核对旧前缀拒绝；`../../../crates/oasis7_wasm_materializer/src/lib.rs` 的 builtin_wasm_env_non_empty_reads_oasis7_prefix / rejects_removed_old_brand_prefix 仅对应 OASIS7_BUILTIN_WASM_*。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 命名检查不证明构建、可用性或发布权限。 本次未运行。 |
| [NFR-WDBP-1](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-1) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | NFR-WDBP-1: 同一源码、同一 builder image digest、同一 `linux-x86_64` container platform 的 canonical wasm hash 可复现率必须为 `100%`。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [NFR-WDBP-2](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-2) | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | NFR-WDBP-2: Docker canonical build 失败日志必须在一次执行内定位到 `builder_image_digest`、`module_id`、`expected`、`actual` 或容器入口失败原因。 | `../../../scripts/build-wasm-module.sh`、`../../../docker/wasm-builder/Dockerfile` 与 [wrapper fake-Docker 回归](../../../scripts/tests/build-wasm-module.test.sh)：检查缺 Docker、缺镜像、自定义镜像不匹配拒绝、retag 后仍使用选中 image ID；真实构建另在同候选 Docker 环境验证；核对 toolchain/rust-src/target/canonicalizer 版本及 build_manifest_hash 输入，失败日志在一次执行内包含 module/image/expected/actual 或容器入口原因。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 本次未运行。 |
| [NFR-WDBP-3](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-3) | [单 canonical 发布 hash](#build-publish-hash-contract) | NFR-WDBP-3: 发布级 hash manifest 不再依赖宿主平台集合扩容；宿主平台差异不应影响发布 hash 空间。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；对同候选适用 m1/m4/m5 执行既有 sync --check，核对 --check 前后 tracked manifest/identity 未被改写、每个发布 manifest 仅有 linux-x86_64 token，并比对实际 packaged wasm、receipt 和 identity；`../../../scripts/ci-verify-m1-wasm-summaries.py` 核对 module_hashes/manifest_platform_hashes/receipt_evidence。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 不证明治理激活、签名或历史工件长期可用。 本次未运行。 |
| [NFR-WDBP-4](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-4) | [单 canonical 发布 hash](#build-publish-hash-contract) | NFR-WDBP-4: 本地默认路径在无显式授权时不得修改 tracked manifest / identity；CI 也不得写入。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；对同候选适用 m1/m4/m5 执行既有 sync --check，核对 --check 前后 tracked manifest/identity 未被改写、每个发布 manifest 仅有 linux-x86_64 token，并比对实际 packaged wasm、receipt 和 identity；`../../../scripts/ci-verify-m1-wasm-summaries.py` 核对 module_hashes/manifest_platform_hashes/receipt_evidence。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 不证明治理激活、签名或历史工件长期可用。 本次未运行。 |
| [NFR-WDBP-5](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-5) | [生产 source compile 边界](#build-source-policy-contract) | NFR-WDBP-5: 生产态 `ModuleSourcePackage` 不得要求 runtime 节点本地具备 Docker 才能执行共识路径。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；在同候选 production 入口检查 effective ReleaseSecurityPolicy 并提交源码编译 action，要求拒绝；dev/test 显式放宽另测；`../../../crates/oasis7_runtime/src/world/mod.rs` 的 production_hardened 与 `../../../crates/oasis7_runtime/src/module_source_compiler.rs` 仅提供静态定位。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 本次未运行。 |
| [NFR-WDBP-6](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-6) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | NFR-WDBP-6: 发布证据报告若缺少 `darwin-arm64` Docker canonical summary，必须在机器可读输出中明确标示 `cross_host_evidence_pending=true` 或同等阻断状态，避免把 Linux-only 结果误判为 full closure。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [NFR-WDBP-7](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-nfr-wdbp-7) | [生产 release policy 与授权](#build-release-policy-contract) | NFR-WDBP-7: 生产入口 hardened release policy 的默认值必须可由自动化验证，不允许依赖人工约定或测试专用辅助调用。 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；依原详细设计 §5.9 在真实 production/candidate 入口读取四个 effective policy 布尔值、验证应拒绝的 action/签名/fallback；`../../../crates/oasis7_runtime/src/world/mod.rs` 与 `../../../crates/oasis7_runtime/src/world/release_manifest.rs` 静态核对，不用构造器存在替代全部入口绑定。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未重新核实全部生产入口、签名/最终性或发布状态。 本次未运行。 |
| [BUILD-01](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-1) | [Receipt、源码闭包与工件摘要](#build-receipt-contract) | 固定 image/platform/source/tooling/wasm 身份与单 token；分项检验，不以 scope fixture 代签 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；`../../../tools/wasm_build_suite/src/lib.rs` 的 source_hash_tracks_local_path_dependency_changes、canonicalize_wasm_bytes_drops_all_custom_sections；`../../../crates/oasis7_wasm_build/src/lib.rs` 的 source_hash_changes_when_workspace_ancestor_lockfile_changes；同候选核对真实 receipt、输入与输出 hash，不用 fixture 代签真实工件。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 仅构建身份子范围；receipt 的 recipe digest 不独立证明执行镜像字节恒等。 本次未运行。 |
| [BUILD-02](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-2) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | 同候选实际 Linux+Darwin Docker summaries；Linux-only 为 partial | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | [生产 release policy 与授权](#build-release-policy-contract) | node proof、production source compile 与 materializer fallback 分别核对，不能互相代签 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；依原详细设计 §5.9 在真实 production/candidate 入口读取四个 effective policy 布尔值、验证应拒绝的 action/签名/fallback；`../../../crates/oasis7_runtime/src/world/mod.rs` 与 `../../../crates/oasis7_runtime/src/world/release_manifest.rs` 静态核对，不用构造器存在替代全部入口绑定。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未重新核实全部生产入口、签名/最终性或发布状态。 本次未运行。 |
| [BUILD-01](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-1) | [Docker wrapper 与固定构建环境](#build-wrapper-contract) | 固定 Docker/platform，拒绝不可用 Docker 与自定义错误镜像；recipe 与执行 ID 分离 | `../../../scripts/build-wasm-module.sh`、`../../../docker/wasm-builder/Dockerfile` 与 [wrapper fake-Docker 回归](../../../scripts/tests/build-wasm-module.test.sh)：检查缺 Docker、缺镜像、自定义镜像不匹配拒绝、retag 后仍使用选中 image ID；真实构建另在同候选 Docker 环境验证；核对 toolchain/rust-src/target/canonicalizer 版本及 build_manifest_hash 输入，失败日志在一次执行内包含 module/image/expected/actual 或容器入口原因。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | wrapper 编排与固定平台本身不独立新增玩家要求；工件可验证性另由工件关系承接。 本次未运行。 |
| [BUILD-01](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-1) | [单 canonical 发布 hash](#build-publish-hash-contract) | 只写一个 canonical linux-x86_64 token，拒绝输出/清单错配 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；对同候选适用 m1/m4/m5 执行既有 sync --check，核对 --check 前后 tracked manifest/identity 未被改写、每个发布 manifest 仅有 linux-x86_64 token，并比对实际 packaged wasm、receipt 和 identity；`../../../scripts/ci-verify-m1-wasm-summaries.py` 核对 module_hashes/manifest_platform_hashes/receipt_evidence。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 不证明治理激活、签名或历史工件长期可用。 本次未运行。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | [生产 source compile 边界](#build-source-policy-contract) | production source compile 拒绝与 dev/test opt-in 独立验证 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；在同候选 production 入口检查 effective ReleaseSecurityPolicy 并提交源码编译 action，要求拒绝；dev/test 显式放宽另测；`../../../crates/oasis7_runtime/src/world/mod.rs` 的 production_hardened 与 `../../../crates/oasis7_runtime/src/module_source_compiler.rs` 仅提供静态定位。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 本次未运行。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | [Node-side proof assembly](#build-node-proof-contract) | 缺失/伪造 node proof 不得用 CI artifact 代签 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；按原详细设计 §5.8.5 的 module-release-node-attestation-flow.sh 生成 canonical proof_inputs/release_evidence_summary.json，再 package proof_payload.json / submit_request.json；固定同候选真实 summaries，检查缺失/错配 proof_cid 拒绝；`../module/online-module-release-legality-closure-2026-03-08.design.md#sr2-release-trust` 独立接收。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 仅验证设计；本次没有运行 proof assembly、签名、提交或共识验证。 本次未运行。 |
| [BUILD-03](wasm-deterministic-build-pipeline.prd.md#sr2-domain-case-3) | [Builtin materialization 与 binary 消费](#build-materialization-contract) | materializer fetch/compile/cache 与 action-level policy 分开核对 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；按 `../../p2p/consensus/builtin-wasm-identity-consensus.design.md#builtin-identity-contract` 核对 source/build/identity 与实际 wasm hash；读取 `../../../crates/oasis7_wasm_materializer/src/lib.rs` 的 fetch/compile/cache 分支并在同候选验证远程错 hash 拒绝与本地 fallback；identity 与 release authority 另验。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | hash 校验不等于 release authorization；本地 fallback 与缓存不能选择 governing version。 本次未运行。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | [跨宿主 summary 与候选证据](#build-cross-host-contract) | 同候选真实跨宿主 Docker compare，缺 Darwin 为 pending | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；同候选运行 `../../../.github/workflows/wasm-determinism-gate.yml` 与 `../../../.github/workflows/wasm-darwin-docker-evidence.yml`；用 `../../../scripts/ci-verify-m1-wasm-summaries.py` 比对适用模块及 receipt/identity/hash，保留缺 Darwin 和错配失败样例；Linux-only 不得标 full。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 跨宿主工件一致性只是确定性执行输入子范围，不代签验证者重执行、finality 或 replay。 本次未运行。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | [生产 source compile 边界](#build-source-policy-contract) | runtime 消费合法 binary；生产源码编译必须外移或关闭 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；在同候选 production 入口检查 effective ReleaseSecurityPolicy 并提交源码编译 action，要求拒绝；dev/test 显式放宽另测；`../../../crates/oasis7_runtime/src/world/mod.rs` 的 production_hardened 与 `../../../crates/oasis7_runtime/src/module_source_compiler.rs` 仅提供静态定位。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未逐入口运行拒绝验证；source compile-off 不覆盖 builtin materializer fallback。 本次未运行。 |
| [PRD-WORLD_RUNTIME-022](wasm-deterministic-build-pipeline.prd.md#sr2-obligation-prd-world_runtime-022) | [生产 release policy 与授权](#build-release-policy-contract) | 生产入口有效策略与拒绝行为不可由测试辅助调用代签 | [S11 验证与证据入口](../../../testing-manual.md#testing-decentralized-module-release-runtime-alerts)；依原详细设计 §5.9 在真实 production/candidate 入口读取四个 effective policy 布尔值、验证应拒绝的 action/签名/fallback；`../../../crates/oasis7_runtime/src/world/mod.rs` 与 `../../../crates/oasis7_runtime/src/world/release_manifest.rs` 静态核对，不用构造器存在替代全部入口绑定。 | 同候选命令/退出码、配置、真实输入与输出 artifact；本次仅静态核读 | 未重新核实全部生产入口、签名/最终性或发布状态。 本次未运行。 |

## 12. 决策、长期风险与未决问题

- 继续单 canonical 发布 hash 与 binary-first runtime；保留现有 source compile、release policy 与 materializer 的独立边界。
- recipe digest 与实际执行 image ID 的差异仍须 builder/release owner 在改变镜像或发布政策前处理；不能用配置相等、源码测试定义或本次文档检查裁定目标已满足。
- 新候选、镜像/toolchain/canonicalizer/source closure、production 入口或 module set 变化时，QA 与各 owner 重核适用证据。历史 run/阶段完成说明不移作新候选证明。
- DWE-001 的全部验证者/权威结果与 DWE-004 的 activation、历史 replay、工件长期可用性仍由既有 runtime/P2P/QA 组合合同接收；本文不扩大局部工件证据的结论。

## 原详细设计与历史记录

以下保留原流程、字段、策略矩阵和历史证据；当前静态差距和证据限制见前部，不以旧阶段“已完成”代签当前候选。

- 对应需求文档: `doc/world-runtime/wasm/wasm-deterministic-build-pipeline.prd.md`
- 稳定证据入口: `doc/world-runtime/wasm/evidence.md`

审计轮次: 3

## 1. 设计定位
本设计把 oasis7 的 WASM 发布级构建从“宿主机护栏 + keyed hash 对账”升级为“Docker canonical builder”。目标不是否定现有脚本和 build suite，而是把它们放进同一个 pinned 容器镜像，让宿主平台不再参与发布 hash 的生成。

实施任务、候选状态和 CI run 历史不在本文维护；它们由 GitHub task issue /
Project 和 Git history 追溯。可长期复用的验证入口收敛在
[`evidence.md`](evidence.md)。

## 2. 现状盘点

以下为原 2026-03-18 盘点及其后标注的历史补充；不是本次冻结候选的执行结论。当前静态差距以本文前部为准，历史 run 不移用为当前 candidate 的跨宿主或生产证明。

| 层级 | 当前实现事实（2026-03-18） | 与 Docker-first 目标的差距 |
| --- | --- | --- |
| 容器基础设施 | `docker/wasm-builder/Dockerfile`、`scripts/build-wasm-module.sh` 与 canonical builder digest 已落地。 | canonical builder 已存在，跨宿主证据已由 self-hosted Darwin Docker workflow 产出；repo 内保留 run/job 索引，不提交 workflow artifact 二进制。 |
| 构建入口 | `scripts/build-wasm-module.sh` 已强制 `docker run --platform linux/amd64`，且显式拒绝 host-native fallback。 | 入口已收敛，但仍需把“stable gate”和“cross-host full closure”严格区分。 |
| 构建工具 | `tools/wasm_build_suite` 输出 `build receipt`、`source_hash`、`build_manifest_hash`、`builder_image_digest` 与 `container_platform`。 | [版本化输入规则](#build-source-input-rule)由共享 hasher、receipt 与 identity/summary 消费者承接；历史 receipt 保持 legacy，容器候选、evidence 汇总与 release gate 分别验证。 |
| manifest 策略 | builtin hash manifest 已改为单 canonical token `linux-x86_64=<sha256>`；identity 生成已切换为 receipt 驱动。 | 写路径已收敛，cross-host report 已拿到真实 `darwin-arm64` Docker evidence。 |
| source compile | `compile_module_artifact_from_source` 仍保留源码包编译能力，但 production `ReleaseSecurityPolicy` 已默认拒绝该 action；仅 dev/test 可显式使用。 | external builder worker 仍未落地，当前以 production default-disable 先收敛 runtime 权限面。 |
| CI 校验 | `.github/workflows/wasm-determinism-gate.yml` 当前已收敛为 GitHub-hosted `linux-x86_64` stable gate，并支持导入外部 summaries；原 `.github/workflows/wasm-darwin-docker-evidence.yml`（已退役）曾用于手动调度 self-hosted Darwin Docker runner 产出真实 `darwin-arm64` bundle 并触发 Linux cross-host verify。 | `WDBP-3` 的真实 `linux-x86_64 + darwin-arm64` evidence 已在 main run `28297899706` 产出；GitHub-hosted macOS 仍不作为 Docker evidence producer。 |
| runtime 消费策略 | runtime 侧已支持 production policy 关闭 source compile / local signing / builtin fallback，且 production-facing 入口已补 hardened policy 绑定证据。 | WDBP-3.3 已完成；后续风险只保留入口扩展时的回归防护。 |

## 3. 设计原则
- 原则-1：publish hash 只来自 canonical container，不来自宿主机。
- 原则-2：builder image digest 是构建身份的一部分，必须进入 receipt 与审计链路。
- 原则-3：runtime 节点是 binary consumer，不是 source builder。
- 原则-4：CI 验证 Docker reproducibility，不拥有生产 manifest 写权限。
- 原则-5：source compile 要么走同一外部 Docker builder，要么明确降级为 dev/test only。

## 4. 目标态架构

```text
repo source / ModuleSourcePackage
          |
          v
host wrapper
scripts/build-wasm-module.sh
          |
          v
docker run --platform linux/amd64
builder-image@sha256:...
          |
          v
containerized wasm_build_suite
          |
          v
canonical packaged wasm
          |
          +------------------------------+
          |                              |
          v                              v
     build receipt                identity / release evidence
          |                              |
          +--------------+---------------+
                         v
        single canonical publish hash
      (manifest token: linux-x86_64=<sha256>)
                         |
                         v
               DistFS / release manifest
                         |
                         v
              runtime fetch -> verify -> execute
```

关键变化：
- 宿主平台不再直接生成发布 hash。
- `linux-x86_64` 容器平台成为唯一 canonical publish 平台。
- keyed manifest 从“多宿主发布 hash 集合”收敛为“单 canonical token”。

## 5. 详细设计

<a id="build-materialization-detail"></a>
### 5.0 Builtin 工件 materialization

- `m1/m4/m5` 的 canonical binary 经 sync/check 与 SHA-256 manifest 对账后，由 `hydrate_builtin_wasm` 写入按 SHA-256 配置的 `LocalCasStore`。
- materializer 读取 DistFS candidate 后复算 SHA-256；本地候选不可用时，当前实现仍会继续 fetch 与 builtin source-compile fallback。materializer 不接收 identity、receipt 或 release policy。
- fetcher、外部 compiler 和默认构建脚本的每次调用须独占 `repo_root/.tmp` 下的工作目录，保持 Docker 挂载可达；通过原子创建取得目录所有权，名称碰撞时重选，其他创建错误直接返回。时间戳不作为唯一性保证；调用只清理自己取得的目录，不复用或删除其他并发调用及已有目录的产物。
- DistFS 只承载 binary materialization/cache，不改变 canonical build/identity 的权威关系。identity/receipt/signature/release policy 由外围 artifact selection / release-gated pipeline 校验；`Action::CompileModuleArtifactFromSource` 的 production policy gate 不覆盖 builtin materializer fallback，不能据此声明生产入口已经关闭后者。

<a id="build-image-detail"></a>
### 5.1 Canonical Builder Image
目标新增一份固定 builder image，例如：
- `docker/wasm-builder/Dockerfile`
- 镜像通过 digest pin 引用，而不是仅用 tag。

镜像内必须固定：
- Rust toolchain 版本
- `rust-src`
- `wasm32-unknown-unknown`
- canonical packaging 所需依赖
- `tools/wasm_build_suite`
- 统一 workspace 路径，例如 `/workspace`

设计要求：
- builder image 是发布级构建环境的真源。
- `build_manifest_hash` 的输入至少包含：
  - `builder_image_digest`
  - `container_platform=linux-x86_64`
  - build profile
  - canonicalizer version
  - build suite version / contract version

<a id="build-wrapper-detail"></a>
### 5.2 Host Wrapper
`scripts/build-wasm-module.sh` 的职责要改写为：
- 校验 Docker 可用。
- 组装 `docker run` 参数。
- 绑定只读源码挂载与可写输出目录。
- 把 `module_id`、`manifest_path`、`profile` 转交给容器内 build suite。

约束改为：
- 不再保留 host-native fallback。
- Docker 不可用时直接失败，避免任何宿主直编结果进入发布链路。
- wrapper 只接受同一 workspace root 下的 `manifest_path + out_dir`，并统一映射到容器内 `/workspace`。

<a id="build-suite-detail"></a>
### 5.3 Containerized Build Suite
`tools/wasm_build_suite` 无需替换，但需重新定位：
- 过去：host 工具。
- 未来：container-internal canonical builder。

保留能力：
- `cargo metadata/build --locked`
- workspace `build.rs` / `proc-macro` guard
- custom section stripping
- metadata 输出

新增能力：
- 输出 `build receipt`
- receipt 至少包含：
  - `builder_image_ref`
  - `builder_image_digest`
  - `container_platform`
  - `module_id`
  - `source_manifest_path`
  - `source_hash`
  - `build_manifest_hash`
  - `canonicalizer_version`
  - `wasm_hash_sha256`
  - `wasm_size_bytes`

<a id="build-manifest-detail"></a>
### 5.4 Manifest / Identity Migration
当前 manifest 的主要问题是把宿主平台差异直接放进发布清单。

Docker-first 目标态：
- 发布级 manifest 只保留一个 token：
  - `linux-x86_64=<sha256>`
- 这里的 `linux-x86_64` 表示 canonical builder container platform，而不是要求宿主机必须是 Linux。

迁移策略：
1. 读路径先兼容多 token。
2. 写路径改为只写 canonical token。
3. CI 阻止新的 `darwin-arm64` 发布 token 进入仓库。
4. release manifest / identity / attestation 逐步只引用 canonical token。

Identity manifest 需要扩展：
- 从“source hash + build manifest hash + hash tokens”
- 升级为“source hash + build manifest hash + builder image digest + canonical token”

<a id="build-source-detail"></a>
### 5.5 Source Package Compile Policy
这是本设计最大的边界调整。

当前问题：
- `compile_module_artifact_from_source` 仍存在于 runtime 代码面，但 production 路径已经不能再直接执行它。
- external builder worker 还未落地，因此当前阶段通过 production policy default-disable 来阻断 Docker daemon 进入 runtime 热路径。

当前落地态：
- 生产态 source compile 已被 `ReleaseSecurityPolicy` 默认禁用。
- runtime 生产路径只接收已经构建好的 wasm artifact；源码包编译 action 会被拒绝并要求使用 external Docker builder。
- dev/test 仍可显式使用该路径，便于保留现有回归与实验工作流。

推荐两段式流程：
1. runtime / 发布层提交 `ModuleSourcePackage`
2. external builder worker 调用 Docker canonical builder，返回：
   - `wasm_bytes`
   - `source_bundle_hash`
   - `build receipt`

这样 runtime 继续是 binary-first consumer。

<a id="build-ci-detail"></a>
### 5.6 CI And Release Verification
CI 需要改成比较容器输出，而不是比较 host-native 输出。

目标 workflow：
1. macOS runner 安装 Docker Desktop / 可用 Docker CLI。
2. Linux runner 安装 Docker。
3. 两边都运行同一个 wrapper script。
4. 两边 summary 都导出 canonical container hash。
5. compare job 要求两边 hash 完全一致。

release gate 需要新增的固定结论：
- `builder image digest matched`
- `canonical token matched`
- `docker-only path enforced`
- `cross-host evidence complete` 或 `cross-host evidence pending`
- `production release policy hardened by default`

<a id="build-consumption-detail"></a>
### 5.7 Runtime Consumption
runtime 的最终消费模型不变，仍是 binary-first：
1. 从 release manifest / DistFS 获取 binary。
2. 校验 canonical hash。
3. 校验 identity / signature / receipt 绑定。
4. 注册 artifact 并执行。

变化在于：
- canonical hash 现在来自 Docker builder。
- runtime 不再需要解释多个宿主平台发布 hash。

<a id="build-cross-host-detail"></a>
### 5.8 Cross-Host Evidence Closure Design
这是 `WDBP-3` 曾经的 P0 剩余切片；历史记录由 self-hosted Darwin Docker runner 与 main run `28297899706` 收口。本节保留 stable gate 与 full-tier evidence 的分层规则，防止后续把 GitHub-hosted Linux-only gate 误写成跨宿主 closure。

#### 5.8.1 双层 gate 模型
- `stable gate`
  - 运行环境：GitHub-hosted `ubuntu-24.04`
  - 目的：持续验证 canonical builder、receipt、identity、single token、report 脚本本身没有回退。
  - 结论上限：`linux-only stable`
- `full-tier cross-host evidence`
  - 运行环境：`linux-x86_64` + 至少一条 Docker-capable `darwin-arm64`
  - 目的：验证“相同 builder image digest + 相同源码输入”在真实跨宿主 Docker 环境下仍收敛到同一 canonical hash。
  - 结论上限：`cross-host closed`

设计约束：
- 任何缺少 `darwin-arm64` Docker canonical summary 的发布候选，都只能得到 `stable gate passed / cross-host pending`。
- 不允许把 `linux-x86_64` 单宿主结果写成 `SC-1 fulfilled`。

#### 5.8.2 Summary Import Contract
`scripts/wasm-release-evidence-report.sh` 的导入语义需要成为正式证据协议，而不是临时绕行。

外部 Docker-capable runner 推荐先产出一个标准 bundle，再进入 verify/report：
- `scripts/package-wasm-summary-bundle.sh`
  - 负责把 `m1/m4/m5` summary 规范化为同一 bundle 目录或 `.tar.gz`
- `scripts/stage-wasm-summary-imports.sh`
  - 负责把 GitHub-hosted Linux summary 与外部 bundle 合并到同一 verify 输入目录

每个导入 summary 必须至少包含：
- `runner_label`
- `host_platform`
- `canonical_platform=linux-x86_64`
- `builder_image_digest`
- `canonicalizer_version`
- `module_set`
- `module -> wasm_hash`
- `receipt_evidence`

外部 bundle manifest 至少包含：
- `schema_version`
- `runner_label`
- `host_platform`
- `module_sets`
- `summary_files`

report 聚合时必须输出：
- `expected_runners`
- `received_runners`
- `missing_runners`
- `cross_host_evidence_pending`
- `canonical_hash_consistent`
- `receipt_evidence_consistent`

推荐 machine-readable 结论：

```json
{
  "module_set": "m1",
  "stable_gate_passed": true,
  "cross_host_evidence_pending": false,
  "expected_runners": ["linux-x86_64", "darwin-arm64"],
  "received_runners": ["linux-x86_64", "darwin-arm64"],
  "gate_result": "cross-host-closed"
}
```

#### 5.8.3 External Evidence Dispatch Runbook
真实 Docker-capable `darwin-arm64` runner 可用后，full-tier 证据产出流程固定为：

优先使用手动 CI 路径：

1. 在 GitHub Actions 手动触发 `Wasm Darwin Docker Evidence`。
2. `runs_on_json` 填写真实 Docker-capable macOS ARM64 self-hosted runner labels，默认值为 `["self-hosted","macOS","ARM64","docker"]`。
3. `collect-darwin-docker-summaries` job 会做 `Darwin arm64 + docker linux/amd64` preflight，并产出 `darwin-arm64-wasm-summary-bundle` artifact。
4. `verify-with-linux-summaries` job 会下载该 artifact、收集 `linux-x86_64` summaries、导入 darwin bundle，并产出 `darwin-arm64-wasm-release-evidence-report` artifact。
5. 该 report 的 `summary.json` 满足下方 closure 条件后，才可把 `WDBP-3.2` 视为完成。

历史正式收口证据（不代表当前候选）：`Wasm Darwin Docker Evidence` main run `28297899706` 已通过；`collect-darwin-docker-summaries` job `83840926310` 在 self-hosted Darwin runner 上产出 bundle，`verify-with-linux-summaries` job `83843884654` 完成 Linux summary 收集、Darwin bundle 导入与 cross-host report 上传。

如果 self-hosted runner 不能直接接入仓库 workflow，则使用外部 dispatch 路径：

1. 在外部 runner 上收集 `m1/m4/m5` summary，并生成标准 bundle：
   - `./scripts/package-wasm-summary-bundle.sh --out-dir <bundle-dir> --archive <bundle.tar.gz> --runner-label darwin-arm64`
2. 将 `<bundle.tar.gz>` 上传到 GitHub Actions runner 可访问的 URL（例如 release asset、对象存储或受控静态下载地址）。
3. 在仓库内触发 `Wasm Determinism Gate` workflow_dispatch：
   - `./scripts/dispatch-wasm-determinism-gate.sh --bundle-url <https-url> --runner-label darwin-arm64`
4. verify job 会自动执行：
   - 下载 GitHub-hosted `linux-x86_64` summaries
   - `stage-wasm-summary-imports.sh` 合并本地 Linux summary 与外部 bundle
   - `wasm-release-evidence-report.sh` 生成 `summary.md/json`
5. 只有当 `summary.json` 同时满足以下条件时，才可把 `WDBP-3.2` 视为完成：
   - `received_runners` 覆盖 `linux-x86_64,darwin-arm64`
   - `cross_host_evidence_pending=false`
   - `gate_result=cross-host-closed`
   - `canonical_hash_consistent=true`
   - `receipt_evidence_consistent=true`

交付约束：
- bundle URL 必须可被 GitHub-hosted verify job 直接下载。
- 外部 runner 必须实际跑 Docker canonical builder，不能只转存 host-native 结果。
- 正式 closure 证据应记录 workflow run URL、job id 与对应 report artifact 名称；workflow artifacts 受 GitHub Actions retention 管理，不作为 repo-tracked binary 长期归档。

#### 5.8.4 证据来源分层
为避免把开发回归、CI 回归、生产候选证据混写，evidence source 需要分层：
- `ci-hosted-linux`
- `external-builder-macos`
- `release-node-attestation`

排序原则：
1. 先验证所有 source 的 `builder_image_digest`、`build_manifest_hash`、`canonicalizer_version` 一致。
2. 再比较 canonical wasm hash。
3. 最后才允许给出 `cross-host closed`。

若任一步失败：
- 保留已有 Linux stable gate 结果；
- 将 cross-host 状态标为 `blocked`；
- 不回滚到 host-keyed manifest。

<a id="build-proof-detail"></a>
#### 5.8.5 Node-Side Proof Assembly
CI/report 只能提供开发期或候选期证据；真正进入 `ModuleReleaseSubmitAttestation.proof_cid` 的 payload 需要由发布节点本地重新装配。

固定入口：
- `scripts/module-release-node-attestation-flow.sh`

节点侧固定流程：
1. 从本机收集 summary，或导入预收集 summary / 外部 bundle。
2. 运行 `scripts/wasm-release-evidence-report.sh` 做多 runner verify，输出人读/机读报告。
3. 将报告依赖的 per-runner summary 做 canonicalize，剥离 `generated_at_utc`、本地路径、run dir 等非语义字段。
4. 生成稳定的 `proof_inputs/release_evidence_summary.json`，只保留：
   - `required_runners / expected_runners / received_runners`
   - `stable_gate_passed / cross_host_evidence_pending / cross_host_closed / gate_result`
   - 每个 `module_set` 的 gate 结论与 canonical summary 文件 `sha256`
5. 再调用 `scripts/package-module-release-attestation-proof.sh` 生成正式 `proof_payload.json + submit_request.json`。
6. 如需直接入链，再调用 `scripts/submit-module-release-attestation.sh`。

设计约束：
- `proof_cid` 不得依赖 report 运行时目录、日志时间戳或宿主机临时路径。
- 人读报告与 verify log 可以保留在 run dir 内供排障，但默认不进入 proof payload 的 canonical evidence 集。
- 发布节点可选择 `--require-cross-host-closed`，在 full-tier 候选阶段把 `conditional-go` 直接升级为阻断。

<a id="build-policy-detail"></a>
### 5.9 Production Release Policy Binding
这是 `WDBP-3.3` 的设计边界；原阶段记录 production-facing 入口已补 hardened policy 绑定证据，本节保留为后续入口扩展时的约束。

#### 5.9.1 策略矩阵

| 运行形态 | `allow_builtin_manifest_fallback` | `allow_identity_hash_signature` | `allow_local_finality_signing` | `allow_runtime_source_compile` | 预期用途 |
| --- | --- | --- | --- | --- | --- |
| dev | `true` | `true` | `true` | `true` | 本地调试、实验工作流 |
| test | `true` 或按用例覆写 | `true` 或按用例覆写 | `true` 或按用例覆写 | `true` 或按用例覆写 | 定向回归、拒绝路径测试 |
| production | `false` | `false` | `false` | `false` | 节点执行、发布候选、线上验收 |

设计要求：
- production 不是“调用方约定”；必须在主运行入口自动绑定。
- dev/test 的放宽必须是显式 opt-in，不能继续复用默认值伪装成产品路径。

#### 5.9.2 主运行入口绑定点
本轮设计要求至少覆盖以下入口：
- `oasis7_chain_runtime`
- 任何由 launcher 拉起的 chain runtime 生产路径
- runtime 相关 release / acceptance 脚本入口

绑定策略：
1. 入口解析出运行模式或发布配置。
2. 若模式属于 release / prod / candidate，创建 `World` 后立即应用 hardened policy。
3. 在 status / evidence 输出中打印实际生效的四个布尔值。
4. 若入口没有进入 hardened policy，不允许给出 production-ready 结论。

#### 5.9.3 可验证证据面
除行为拒绝测试外，还需要显式配置证据：
- `status.json` / `summary.md` / release gate 报告中写出 effective policy
- 节点验收脚本断言四个布尔值均为 `false`
- 若任一值为 `true`，报告必须输出 `production_release_policy_not_hardened`

推荐 evidence 字段：

```json
{
  "release_security_policy": {
    "allow_builtin_manifest_fallback": false,
    "allow_identity_hash_signature": false,
    "allow_local_finality_signing": false,
    "allow_runtime_source_compile": false
  }
}
```

#### 5.9.4 与 source compile gate 的关系
`WDBP-4` 解决的是“source compile 在 production 默认被拒绝”；原 `WDBP-3.3` 阶段记录把同类 hardened policy 绑定至主入口并写出证据；当前候选仍须按本节复核。

边界：
- `WDBP-4` 不再新增 source compile 业务设计。
- `WDBP-3` 只负责入口绑定与证据化，不改变 source compile reject 语义本身。

## 6. 角色分工

| 角色 | 负责内容 |
| --- | --- |
| `producer_system_designer` | 明确“容器解决漂移、runtime 不再直接编译源码”的目标边界 |
| `wasm_platform_engineer` | builder image、wrapper、receipt、manifest migration、cross-host evidence 协议与报告字段 |
| `runtime_engineer` | source compile 外移或 gating、release manifest 消费、production entry hardened policy 绑定 |
| `qa_engineer` | multi-runner Docker compare、失败签名、stable/full-tier 结论区分、policy 绑定复验 |

## 7. 失败模型与阻断点

| 失败点 | 触发位置 | 阻断行为 |
| --- | --- | --- |
| Docker 不可用 | host wrapper | 直接失败，不允许回退成发布级 native build |
| image digest 未 pin 或不匹配 | wrapper / receipt verify | 阻断发布 |
| container output 与 tracked canonical token 不一致 | sync/check | 阻断并报告 `module_id + expected + actual` |
| macOS/Linux 跑同一容器得出不同 hash | CI compare | 阻断并归类为 builder reproducibility defect |
| production runtime 仍启用 host source compile | runtime config gate | 启动即拒绝或 action rejected |
| GitHub-hosted gate 仅有 Linux summary | release evidence report | 允许 stable gate 通过，但 cross-host 结论必须保持 `pending` |
| production entry 未绑定 hardened release policy | runtime status / acceptance script | 直接 `no-go`，不得以测试辅助调用替代 |

## 8. 迁移计划
- M0：修正文档为 Docker-first 目标态。
- M1：新增 builder image 与 wrapper，保留读路径兼容。
- M2：manifest/identity 只写 canonical token。
- M3：runtime source compile 外移到 external builder 或 production 默认禁用。
- M4：CI / release gate 全量切换到 Docker reproducibility compare，并引入 stable gate 与 full-tier evidence 分层。
- M5：主运行入口默认绑定 hardened release policy，并把 effective policy 输出到 release evidence / acceptance report。

## 9. 设计边界
- Docker 只解决发布级构建确定性，不进入 wasm 执行期 sandbox。
- 本设计不要求立即删除现有 build suite；它是容器内核心执行器。
- 本设计不把 CI 变成生产发布者；CI 只是运行同一容器镜像做验证。

## 10. Source package guardrail 与生产边界

- 生产 runtime 不执行 host source compile，也不回退到仓库 build script；它只消费 external Docker canonical builder 产生的 binary、manifest 与 receipt。
- dev/test 显式 opt-in 的 source package 入口必须限制文件数量、单文件/总字节数和相对路径，拒绝绝对路径与 `..`，在隔离临时目录中以最小环境和明确 timeout 执行。
- dev/test 编译失败返回结构化 policy/validation 原因；这些 guardrail 只降低测试工具污染风险，不等价于 OS container、seccomp 或生产级 sandbox。
- 任何面向发布的产物仍必须重新进入 canonical builder、hash/identity/receipt 校验链；dev/test compile 结果不能直接提升为 publish authority。
