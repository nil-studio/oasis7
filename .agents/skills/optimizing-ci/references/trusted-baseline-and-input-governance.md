# 分册：受信基线不变量设计、结构化输入路由与消除前置微 PR

本分册聚焦 CI 门禁自身的工程可演进性：在不削弱 `policy_sha` 权威隔离与 fail-closed 安全边界的前提下，消除“为了合入一个正常业务/工作流 PR，不得不先向 `main` 提一个几行白名单过渡微 PR”的流程摩擦与双跑浪费。

## 1. 两步式前置微 PR 的三类产生根因

当仓库频繁冒出仅修改 1–2 个测试或规划脚本的前置 `Chore` PR（如历史上的 `#6759`、`#6819`、`#6830`、`#6909`、`#6916`、`#6923`）时，先按以下三类根因归类，再对症做根因收敛而非继续叠加单点白名单：

| 现象 | 真实根因 | 根治手段 |
| --- | --- | --- |
| 演进中的 crate 新增合法依赖或切走旧伞包 import，被 `workflow-governance` 的旧 `main` 测试拦死 | 受信基线测试写成了**演进态精确快照**（如 `set(deps) == {...}` 或写死旧路径 import），而非架构红线不变量 | 改写为**单调边界不变量**（见 §2） |
| 新增常规脚本、包驱动或静态 golden 测试夹具（`.json`/`.cbor`）触发 `UnknownInputsError`、`TestPolicyError` 或 CodeQL `unregistered input` | 路径/包清单采用**逐文件枚举或多处手写副本**，缺少受管职责目录与结构化边界判定 | 建立**受管目录 + 结构化排他守卫 + 单一真源**（见 §3） |
| 合法调整工作流拓扑、汇总口径或拆迁断言时，因整个测试文件被 `policy_sha` 全量执行并冻结方法名而无法同 PR 自审 | 高频演进套件未做“固定安全红线 vs 候选完整回归”分层，或 `FIXED_TESTS` 混入了易变拓扑细节 | 提炼非空 `FIXED_TESTS` 红线并纳入 `EVOLVING_POLICY_TESTS`，同步清理旧拆单文档（见 §4） |

---

## 2. 受信基线断言设计：写“单调边界不变量”，禁写“演进态精确快照”（`#6922`、`#7057`）

任何由 `policy_sha`（`main`）加载并针对候选工作区或分片回执执行的校验（如 `scripts/tests/ci-bin-ownership.test.py`、各 `FIXED_TESTS` 用例及 `required-gate` 直接校验器），编写与评审时严守四条准则：

1. **依赖边界用“核心子集 + 禁区黑名单”，禁锁精确全集**：
   - **反模式**：对仍在承接拆迁或迭代的 crate 写 `self.assertIn(set(deps), (old_set, old_set | new_edge))`。每新增一个合法依赖（如 `url`、`reqwest`、`tracing`）都会迫使开发者先提独立白名单 PR。
   - **正模式**：统一采用 **`required_core_edges.issubset(deps)`**（锁定不可退化的核心职责边与 `default-features = false` 等关键约束）加 **`forbidden_direct.isdisjoint(resolved)` / 传递本地路径闭包 `forbidden_transitive.isdisjoint(resolved)`**（递归禁止回流 `oasis7` 伞包、反向依赖上层宿主/CLI/Viewer/Worker 或越权引入 `wasmtime`/`libp2p`，同时解析 `{package = "...", path = "..."}` 别名防绕过）。
2. **跨切片拆迁断言兼容“门面存废双态”**：
   - 在 `[Slice: Dark] -> [Slice: Adapter] -> [Slice: Cutover]` 推进及薄门面清理期间，断言**“至少存在一个活跃 owner、无重复定义且消费者指向规范接口”**，对历史兼容门面使用 `if legacy_path.is_file():` 校验纯重导出，允许后续 Cutover 或薄 shim 清理单 PR 直接删除旧门面而不触发基线判红。
3. **职责归位：不在 Python 治理脚本枚举业务函数与负例名**：
   - 受信基线只守跨包所有权、方向矩阵与可执行目标边界；模块内部的具体业务函数签名、错误文本和单测用例覆盖留给目标 crate 自身的 Rust 单测与 `cargo-dev-architecture.py` 承接。
4. **直接门禁分片校验器验“集合划分不变量”，禁重算候选 LPT 权重（`#7057`）**：
   - 在 `workspace_support_direct_gate_version` 等零检出直验拓扑中，分片执行端（如 `custody-node`）运行候选 `HEAD` 的 `partition()` 分配文件，而 `required-gate` 运行受信 `policy_sha` 的 `validate_results()`。若校验器用 `policy_sha` 静态耗时表重算 `batches[shard]` 并断言逐片相等，任何拆分慢测试并刷新权重的 PR 都会因跨版本分片漂移在 `required-gate` 判败；
   - **正模式**：`validate_results()` 只断言**严格集合划分不变量**——所有期望分片回执齐全且非空、分片内文件严格有序无重、跨分片两两无交集、全部已执行文件并集精确等于 `context['tests']` 不可变清单（使后续刷新 `FILE_SECONDS` 永久变为单文件单步 PR）；
   - **旧精确分片校验器的单 PR 过渡技巧**：首次解耦仍受旧 `policy_sha` 精确分片约束的脚本时，可为同 PR 新拆出的测试文件暂设与旧 `policy_sha` 未知文件回退公式（如 `max(1, byte_len // 1000)`）完全一致的过渡权重，在单个 PR 内保持跨版本 `partition()` 100% 一致完成拆片提速与校验器解耦。

---

## 3. 输入准入与包清单治理：同 PR 受控登记、受管目录与结构化排他守卫（`#6839`、`#6922`、`#7015`）

- **新增、搬迁重命名与受控 `[patch]` 依赖默认单 PR 收口（`#7015`、`#7678`、`#7683`）**：
  - `ordinary_scope_config_slice_version=2` 支持在同一 PR 内新增 regular 文件并向 `scripts/ci-required-scope.json` 新增受控规则、或退役/替换在候选 `after` 树已零命中的旧 `match` 模式（且 `extract_candidate_added_rules` 已与窄化键白名单解耦，合改 `scripts/ci-tests.sh` 或其他顶层配置键回退 `scope=full` 时仍保留全新路径准入）；
  - 根 `Cargo.toml` `[patch.*]` 与 `[workspace].exclude` 显式绑定的新 `vendor/<dir>/` 补丁包，只要保持纯 `100644` 文件树、提供匹配的 `upstream-source-sha256.json`（及可选不交叠 `local-patch-sha256.json`）并在 `100755` `scripts/ci-tests.sh` 接线 `--manifest-path` `cargo test` 驱动，Required CI 与 CodeQL 均可在同一 PR 内自动完成上游源码自举与固定元数据/嵌入向量路由；
  - `scripts/check-ci-scope-paths.py` 与 `scripts/security/codeql-plan.test.py` 已在门禁中强制校验 `git ls-tree -rz HEAD` 全树零未登记输入，**切勿再为新脚本、测试搬迁或 `[patch]` 补丁升版惯性拆出前置路径登记微 PR**（详见 [减少 Job 数量分册 §3 模式 D](job-count-reduction.md)）。
- **结构化根治触发阈值**：当同一类新增输入连续 **≥ 2 次**需要手工编辑路径/包枚举或触及 `plan-rust-required-scope.py` / `codeql-plan.py` 硬编码分支时，停止逐文件叠加 `match` 或 `elif path == ...`，按以下三步一次性收敛根因：

1. **多处重复配置收敛至单一数据源（Single Source of Truth）**：
   - 如 `#6839` 将散落在 `ci-required-scope.json`、`ci-test-artifacts.py` 与 `ci-tests.sh` 四处的 `oasis7_required_packages` 收敛为从 `ci-required-scope.json` 动态读取并 fail-closed 校验非空/无重复，配合单测锁定 `package_groups` 与驱动解析出的 `-p` 列表严格一致。
2. **按职责建立受管子目录，保留根目录未知路径 fail-closed**：
   - 如 `ci-required-scope.json` 为 `scripts/{governance,ops,packaging,viewer}/**` 预登记职责组映射，新脚本归入对应受管子目录即可自动命中路由；同时保持 `scripts/` 根目录未登记文件与顶层未知目录继续抛 `UnknownInputsError`，不覆盖任何 `CONTROL` 路径。
3. **跨语言敏感规划器使用“结构化排他守卫”（以 `scripts/security/codeql-plan.py` 为例）**：
   - 静态测试夹具不能无条件按 `**/fixtures/**` 全仓放行（避免漏扫 JS/TS `workerd` 或 Python 共享夹具），但可通过可静态证明的排他/消费者并集条件自动归类：
     1. **纯 Rust 夹具排他准入**：匹配 `crates/<crate>/(fixtures|testdata|tests/fixtures|src/**/{fixtures,test_data,test_fixtures,serialization_fixtures})/**` 且后缀属于 `('.json', '.cbor', '.zst', '.signing', '.bin')`、存在 `crates/<crate>/Cargo.toml`、crate 子树不含 `package.json`/`wrangler.toml` 且无 JS/TS/Python 源码引用文件名时直接归入 `rust-repo`；
     2. **混合包、根 `fixtures/` 与 `scripts/tests/fixtures/` 保守并集**：`oasis7_agent_api` 等混合包及根 `fixtures/**` 按跨语言引用并入对应 `python-repo` / `javascript-repo`；`scripts/tests/fixtures/**` 结构化夹具并入 `python-repo` + `actions-repo`；
     3. **清单绑定 `[patch]` 补丁包固定元数据**：仅对 `base`/`head` 根 `Cargo.toml` `[patch.*]` 绑定的 `vendor/<dir>/` 开放根级 `Cargo.toml.orig`/`.gitignore`/`LICENSE*`、`upstream-source-sha256.json`/`local-patch-sha256.json` 及 `include_str!`/`include_bytes!` 嵌入 `.txt` 向量路由，孤立 `vendor/` 目录、未知邻近文件与符号链接继续 **fail-closed**。

---

## 4. `FIXED_TESTS` 红线遴选、`EVOLVING_POLICY_TESTS` 扩充判据与清理“流程惯性”（`#6928`、`#6991`）

### 4.1 `FIXED_TESTS` 入集禁入标准与 `<stem>-*.test.py` 分片自动继承
`scripts/ci-python-control-contracts.py` 对 `EVOLVING_POLICY_TESTS` 及其纯测试子分片（满足 `<parent_stem>-*.test.py` 且在 `policy_sha` 与候选树中均不存在同名连字符或下划线独立实现脚本 `<shard_stem>.py` / `<shard_stem_underscore>.py`，由 `evolving_policy_owner()` 判定）在 `policy_sha` 侧仅运行所属母套件的 `FIXED_TESTS[parent]`，而在候选侧运行完整更新后的母套件与全部分片（`candidate_tasks[path] = None`，零 skip + completion witness + 禁删文件）：
- **必须入集（真安全与权威红线，统一驻留母套件）**：未知输入/删除/重命名阻断、跨分支缓存写隔离与可信 `main` writer 身份、`ci-priority` 同仓 PR 路由限制、`required-gate` / `explicit-full-gate` / `full-gate` 回执防伪造与失败不吞没、只读预览无门禁权限、所有可执行 job 声明 `timeout-minutes`、检查定义摘要固定读取 Git revision（非工作树）、以及核心轻量/签名包无传递重依赖。
- **严禁入集（易随优化演进的拓扑/形态细节）**：具体 job 的精确 `needs:` 数组、Dockerfile 中间层 stage 名与继承边、预构建镜像目标完整枚举、`contract_job_consolidation_version` 归并形态、`main-fast` 具体冷却参数或迁移期模块路径断言。
- **物理拆片防退化红线**：从演进母套件（或已有演进分片）继续拆出新分片时，保持 `<parent_stem>-<topic>.test.py` 命名且避开仓内既有 `<parent_stem>-<topic>.py` / `<parent_stem>_<topic>.py` 辅助脚本名（如 `ci-local-check-command.py`），即可自动继承母套件 `FIXED_TESTS` 红线并命中 `ordinary_scope_config_slice_version=2` 定向切片，**严禁再为 `ci-workflow-core-part*.test.py`、`plan-rust-required-scope-*.test.py`、`ci-formal-process-*.test.py` 的拓扑/镜像更新拆出类似 `#7619`/`#7631`/`#7632` 的前置微 PR**。

### 4.2 何时将新套件纳入 `EVOLVING_POLICY_TESTS`
- 当某个含同名独立 `.py` 脚本的非演进契约套件（如 `scripts/tests/ci-apt-install.test.py`、`ci-postgres.test.py`）因正常策略优化重复出现 `Step 1/2` 双态过渡 PR，或重型子进程套件在 baseline 与 candidate 重复全量执行拖慢 `workflow-governance` 时：
  1. 盘点该套件，提取非空真安全红线列表写入 `FIXED_TESTS` 与 `ci-python-control-contracts.test.py` 的 `REQUIRED_FIXED_TESTS`；
  2. 将该套件路径**同时**加入 `scripts/ci-python-control-contracts.py` 的 `EVOLVING_POLICY_TESTS` 与 `scripts/plan-rust-required-scope.py` 的 `EVOLVING_GOVERNANCE_SPLIT_PARENTS`（由 `test_repository_evolving_shards_and_planner_parents_stay_synchronized` 强制锁定双处一致；由于 `ci-python-control-contracts.py` 位于 `migration_paths` 的 `boundaries` 内，该升级 PR 在满足完整 `scope=full` 组覆盖时可单 PR 平滑自迁移）；
  3. 常规使用边界与本地 `policy_sha` `FIXED_TESTS` 跨版本秒级仿真命令见 [按需选测与快速失败分册 §4](on-demand-scope-and-preflight.md#trusted-control-split-and-simulation)。

### 4.3 门禁松绑必须同步清理“流程惯性文档”（Process Inertia Guard）
- **实证教训（`#6928` → `#6976`/`#6980` → `#6991`；大套件拆片 → `#7619`/`#7631`/`#7632`）**：技术门禁松绑或拆片重构若漏同步演进分片归属与 `.agents/skills/` 文档口诀，会导致后续 Agent 持续惯性拆出无必要的过渡微 PR。
- **强制动作**：凡放宽、拆片、合并或重构 CI 门禁与信任边界的 PR，推送前必须用 `rg` 检索 `.agents/skills/`、`AGENTS.md`、`testing-manual.md` 及相关脚本头部注释，**在同一批次淘汰已过时的多步绕行指令**。

---

## 5. 标准本地验证闭环

修改受信基线契约、`FIXED_TESTS` 分层或 CodeQL / Scope 输入路由规则后，推送前执行：

```bash
# 1. 验证控制契约分层、新增 FIXED_TESTS 真实 worker 见证与所有权契约
python3 -W error scripts/tests/ci-bin-ownership.test.py
python3 scripts/tests/ci-python-control-contracts.test.py SelectionAndMigration GovernanceOwnership TrustedContracts.test_fixed_safety_inventory_exists_in_current_repository RealRustControlFixture -v

# 2. 验证 Scope / CodeQL 输入路由正反例（含未知路径、混合包与跨语言引用 fail-closed）
TMPDIR=/dev/shm python3 scripts/tests/plan-rust-required-scope.test.py
python3 scripts/security/codeql-plan.test.py
python3 scripts/check-ci-scope-paths.py
python3 scripts/tests/check-governance-hygiene.test.py

# 3. 同步设计文档与 Skill 校验
./scripts/lint-skills.sh
./scripts/doc-governance-check.sh
./scripts/check-pr-boundaries.sh --slice Chore --allowed-crates none
git diff --check
```
