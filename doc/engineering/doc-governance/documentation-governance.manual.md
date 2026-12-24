# 文档治理维护手册

本手册只说明维护操作；组织规则、权威边界与裁定原则以 [`doc-structure-standard.design.md`](doc-structure-standard.design.md) 为准。

技术设计正文按 [`system-design-writing-standard.design.md`](system-design-writing-standard.design.md) 的适用内容与需求—设计—验证关系维护，十二段只是可选择的阅读视图。内容与表现设计复用其[共同内容与追踪合同](system-design-writing-standard.design.md#content-design-applicability)。项目管理记录按 [`project-management-record-standard.design.md`](project-management-record-standard.design.md) 维护。生命周期、权限、任务状态和门禁仍只从 [`workflow source of truth`](../workflow/source-of-truth.md) 读取。

## 1. Intake 与分类

1. 先识别读者对象与文档职责，再选择目录和后缀。
2. 产品承诺、跨域组合和端到端成功标准，进入既有 `doc/product/` 四模块之一；实现合同、指标、测试、运维与历史证据留在专业域。
3. 不确定时暂停建档，记录候选目录、冲突的权威和需要裁定的问题，交由对应 domain owner 与 `repository_health_engineer` 复核；不要以新根级目录或双写规避判断。
4. 专业技术设计使用系统设计写作规范；任务、变更与验收事实使用项目管理记录方法，PR 可以直接承载任务，Issue/Project 按需，不在产品或设计正文复制可变状态。

### 1.1 新建与实质变更产品文档的作者步骤

适用路径是 `doc/product/**/*.prd.md` 与 `doc/product/**/*.design.md`。作者在写作前先确认所属四模块、上位 PRD、产品语义 owner、专业 authority 和由哪份实际设计承接，然后按 canonical 规范选择合适的表达。根 PRD 保留既有身份、SC 与真实验收关系；章节顺序和六列追踪仅作兼容示例；专题 PRD 写代表性情境、正常路径、关键选择、代价/风险、失败与恢复、REQ/AC、证据边界和未决问题；design 可以用带路径与 fragment 的 Markdown 链接承接 paired PRD 的 REQ/AC，不复制一份需求。

提交前必须用实际比较范围运行产品内容准入。`base`、`head` 和工作树路径必须显式提供，命令不得用作者标签或评论跳过真实引用与完成声明的核对：

内容门禁使用固定版本的 `markdown-it-py` 解析真实 CommonMark link nodes；作者环境先运行 `python3 -m pip install -r scripts/doc-governance-requirements.txt`。CI 在 required/full test tier 前安装同一依赖，缺少解析器时门禁失败，不回退到正则伪解析。

```bash
OASIS7_PRODUCT_DOC_BASE=<base-ref> \
OASIS7_PRODUCT_DOC_HEAD=<head-ref> \
./scripts/doc-governance-check.sh

# 需要单独观察 changed-product 内容门禁时：
python3 scripts/product-doc-content-check.py \
  --repo-root <worktree-path> \
  --base <base-ref> \
  --head <head-ref> \
  --worktree
```

GitHub PR baseline CI 检查实际测试的合并快照时，先校验 checkout HEAD 等于本次测试 SHA、恰好有两个 parent 且第二 parent 等于事件 PR head，再使用实际第一 parent → 测试 merge 作为文档检查与该 baseline 的 diff 检查范围，避免把事件后 main 独有变化归入本 PR；push 保留事件 before/after，缺失或零身份不静默回退。此 CI 调用方解析不改普通 CLI 显式提供的 base/head，也不改 trusted 选组基线。

上面的显式参数是作者提交、CI 和 PR-prep 的准入合同。普通本地维护若完全没有这些 env 且没有 CI 事件输入，旧的 `doc-governance-check.sh` 可以为兼容性推导 `base=merge-base(HEAD, main)`、`head=HEAD`；显式参数只缺一项，或 CI 事件缺失/部分/格式错误，必须失败，不能借此回退到本地推导。

准入会对新增、复制、重命名和去除空白行/行尾空白/HTML 注释后仍有内容差异的修改运行检查；纯空白/HTML 注释差异按同一机械规则排除，行首缩进变化仍是实质内容，其他修改没有格式豁免。比较范围是 `merge-base(base, head)...head`：`base` 为集成目标、`head` 为待集成源，target-only 变化不进入源范围；`--worktree` 还纳入 staged、unstaged 和 untracked 产品文档。作者/CI/PR-prep 合同中的 base/head/event 缺失、部分存在或格式错误时必须失败，不得静默退回另一个范围。作者必须修复受影响范围内的事实错误：真实路径及 fragment、显式 REQ/AC 引用、局部 ID/HTML anchor 唯一性、已声明关系和正向完成状态的依据。标题关键词、章节编号、固定列数、metadata 字段形状和普遍状态卡只作写作提示，不能据此要求补占位信息。fenced code block 会先从正文剔除，仅作示例，不计入声明或引用；REQ/AC 块和追踪表格的每个关联必须解析到本地声明/anchor 或带路径和 fragment 的真实跨文件 Markdown 链接，不能用其他位置偶然出现的 token 替代。通过门禁不代替语义评审；负责人按实际复杂度、风险和专业问题安排适用评审，不要求所有角色逐一签收。

普通产品文档变更运行 `./scripts/doc-governance-check.sh`、`./scripts/readme-link-check.sh` 和 `git diff --check`，核对受影响文档与反向引用。改变治理规则、范围选择或解析逻辑时，再运行全部适用 checker 回归并审查其在现有文档上的适用结果。PR-prep/CI 使用同一 base/head 合同，不能把本地通过外推成实现或发行结论。

<a id="game-design-coverage-maintenance"></a>
### 1.2 游戏设计领域的覆盖核对

1. 从[产品领域导航](../../product/README.md#game-design-coverage-map)和[完整目录](product-documentation-standard.design.md#game-design-domain-catalog)反查本次受影响领域、直接消费者及实际入口；全游戏或阶段评审逐项考虑完整目录，普通变更只核对本范围。
2. 在原产品/专业条款写清适用、后续范围、不适用理由或待决问题；具体内容按领域最低要求核对，复用准确条款、内容表和素材目录，不创建对称空文档。
3. 分开核对设计、实际内容/资产和验证。涉及真人体验结论时核对[试玩方案](product-documentation-standard.design.md#player-playtest-plan)的参与者、样本限制、任务、信号、判据或探索问题及复测触发；多人、社区或持续服务按[玩家支持与服务边界](product-documentation-standard.design.md#player-support-service-boundaries)核对适用路径和责任。功能双状态沿用原规范；占位素材、历史证据和未验证范围如实标识，不能通过导航或目录计数升级结论。
4. 仅同步变化的导航行，核对来源、归属和已审边界；一次初始盘点保留基线与读取范围，后续来源变动时更新受影响行的核对范围，不续写评审流水。排期与缺口实施继续使用原 PR/Task。
5. 按[阶段证据](product-documentation-standard.design.md#game-design-stage-evidence)核对完成声明，并在当前 PR/Task 保留所审范围、结果与未知。现有 CI 只检查已实现的结构和引用；领域枚举、适用性及语义充分性由作者与适用评审判断。

<a id="non-code-design-maintenance"></a>
#### 1.2.1 内容设计与交付物的作者步骤

1. 按[非代码组织规则](doc-structure-standard.design.md#non-code-design-deliverables)区分产品体验、专业技术、内容/表现设计、实际素材与制作/验证方法。确认原主责和消费者，优先补已有章节，独立长期专题才另建文档并接入原模块导航。
2. 内容设计使用[专业内容模板](product-documentation-standard.templates.md#content-presentation-design-template)，表达适用的核心内容及真实上游、设计条款和验证关系；可以合并章节或只保留一份明确映射。接口、状态、加载、权限、性能等实际技术义务准确交给对应技术设计；无技术义务不虚写技术章节，有技术义务不能用内容分类省略。
3. 在原内容/制作入口按[交付索引模板](product-documentation-standard.templates.md#non-code-deliverable-template)补用途、源文件/导出与版本、规格、依赖、来源/权利及证据。遵守原存储和提交规则，核实引用版本可取得，保留占位、缺失和未核实范围。
4. 批量制作、跨团队交接或共用工具时，在原专业设计/制作手册补齐[内容类型的生产流程](doc-structure-standard.design.md#content-production-pipeline)，核对可编辑真值、转换/导入、关联文件、交接和变更传播；制作方交付与消费方集成分别留有依据。首次采用或实质改变流程时，按[代表性生产验证](product-documentation-standard.design.md#content-scale-evidence)核对真实制作批次与适用的依赖变更，不以静态示例或模板检查代签生产。
5. 组合验收或发行时，从原构建/资源/发布记录核对[该候选实际消费的内容](doc-structure-standard.design.md#content-candidate-composition)。外部素材和生成产物需有关联依据；同一源码或同一 seed 不自动证明实际内容一致。涉及旧消费者、进行中行动或持久状态时，继续沿原兼容与恢复合同处理。
6. 按[验证分配](doc-structure-standard.design.md#content-validation-allocation)核对方法、判据、触发、覆盖和失败处理；手工验收引用具体手册，自动化尚未实施则保留替代方法和缺口。声称扩大生产时，另核初建与重复制作、集成/验证/返工及等待依据，区分实测、预算与估算。参考[现有入口示例](product-documentation-standard.templates.md#non-code-organization-examples)区分静态稿、生成工具、实际成品和运行结果。
7. 更新直接受影响的消费者、实际目录入口与导航，沿 §4 运行既有检查；当前 CI 不检查全部原生素材、许可真实性或审美品质，评审按真实影响补核。普通修改不要求全领域迁移、全仓素材入库或新增状态台账。

最小核对路径是“适用要求 → 原生产/交付入口 → 实际候选 → 方法与结果”。具体误用包括：把资产目录当成实际加载证明、把检查器计划当成已通过结果、把一次精修样例当成稳定产能；分别回到候选关联、实际验证记录和代表性生产依据修正。此路径可在现有评审中完成，不要求每个 PR 另交一份报告。

<a id="11-过程信息归位"></a>
### 1.3 过程信息归位

先按[流程规范的信息归属](../workflow/source-of-truth.md#information-record-placement)区分长期合同、过程、原始证据与派生摘要。具体接收/变化记录使用[项目管理记录方法](project-management-record-standard.design.md)。迁移旧标题时，兼容 fragment 应紧邻对应替代条款或历史记录入口；链接能解析不等于仍指向正确内容。同步文档时更新长期方法/边界；实际测试计数、候选/CI 等待、重试、评审修复和下一轮安排不追加到长期正文。拆分原始 evidence 时保留运行身份、原判定与真实消费者，修复受影响的路径和锚点。文档 corpus 的 hash、语义/证据元数据绑定及冻结组已退役；不再同步这些派生登记，也不以改日期制造新鲜度。

## 2. 产品语义迁移

1. 逐文件清点待迁移源中的产品语义、专业语义与活跃引用。
2. 先将稳定产品语义回填到正确产品模块，再保留或更新专业域权威。
3. 修复活跃引用并运行治理检查；只有产品回填完整、专业权威未丢失时才删除已吸收的源。
4. 源仍须保留时，记录剩余语义、目标权威和删除条件；不得把同一产品承诺长期双写。
5. 每次触达式迁移都按模板的“语义迁移账目卡”把源条款、目标锚点、语义分类、未迁移部分、当前 authority、接收 owner、活跃引用、删除条件和验证结果写回当前 PR 与实际验证记录；产品目录不新增执行台账。
6. `world-rule.md` 或旧附件只能作为背景来源。未核对的旧名称、路径、资源或规则值必须标记为历史/待核对，并链接当前专业 authority，不得写成当前事实。

## 3. 顶层目录与例外

1. 新增、删除或重分类 `doc/` 一级目录时，同批维护该目录真实的 `README.md` 和 `doc/README.md` 中准确指向它的 Markdown 导航。检查器从目录和链接读取现状，不维护独立 registry 或完整路径 allowlist。
2. 目录的职责、主责角色和保留理由写在原 README；既有四个逻辑产品模块保持原决定，一级物理目录不因此被当成新的产品模块。
3. 历史摘要或短周期样本池在原 README 说明用途、适用范围、复核触发和退出条件。入口及导航必须可达，不以虚构空 PRD/design 或新登记 schema 代替真实说明。

## 4. 同步与验证

1. 规则改变先更新 canonical Design，再同步本手册、实际 README/index 导航和 checker/test。
2. 普通文档改动运行 `./scripts/doc-governance-check.sh`、`./scripts/readme-link-check.sh` 与 `git diff --check`，核对受影响文档及删除、重命名两端的反向引用。改变规则、范围选择或解析器时运行全部适用回归，并检查完整适用文档集合；`doc-inventory-report.sh` 与历史内容报告在需要体量或存量分析时使用。
3. 路径、锚点、ID、已声明关系或正向完成证据错误应修复；输入身份、读取、依赖及执行错误必须解决。结构和写法提示由作者结合实际内容判断，不为清空提示补不存在的依据。

### 4.0 全仓严格门禁与专业设计扫描

CI `baseline` 与本地全仓核验在真实仓库工作树运行：

```bash
# 执行变更范围检查后，继续串联全仓严格事实、测试过滤词与三层追溯门禁：
OASIS7_PRODUCT_DOC_BASE=<base-ref> \
OASIS7_PRODUCT_DOC_HEAD=<head-ref> \
./scripts/doc-governance-check.sh --full-corpus

# 单独运行子检查器全仓严格检查（如需仅观察历史告警可显式附加 --warn-only）：
python3 scripts/product-doc-content-check.py --repo-root <worktree-path> --full-corpus
python3 scripts/system-design-traceability-check.py --repo-root <worktree-path> --full-corpus
python3 scripts/doc-core-content-check.py --repo-root <worktree-path> --full-corpus
```

专业设计扫描覆盖当前 `doc/` 下适用的 `*.design.md`，不要求文件已经具有追踪表格，也不依赖 Git diff。产品、小说/fiction、`.governance` 目录和既有规范类 overlay 排除；其余适用专业设计的各生命周期均参与核对，不因此自动恢复旧义务或修改正文。core 全量模式同时覆盖产品文档和这些专业设计；四产品身份与实际声明的生命周期、引用关系仍由产品 checker 核对；字段格式只作提示。

模块根 `doc/<module>/design.md` 同样纳入扫描，并报告模块总览与实际声明的追踪关系。模块总览按架构、组件职责、主链路、数据/状态流和专题导航审读；标题、编号和表格形状只作提示。专题或模块根均可用一份明确的需求—设计—验证映射，旧承接表与验证表继续兼容。更名、合并或删除表格时仍核对实际已声明关系及反向引用，不能用改写标题隐藏断链。

上述 `--full-corpus` 入口现默认执行全仓严格阻断（`#10856`）：事实、关系、非产品 PRD 状态卡、文档 `cargo test` 过滤词 `--strict` 与三层治理追溯 `--strict` 违规均失败阻断，仅标题/章节/表头等写作版式约定保持非阻断提示（单独调用子检查器时仅显式传 `--warn-only` 才降级为警告），且 `--full-corpus` 与 `--base`、`--head`、`--worktree` 互斥。聚合入口中的 base/head 环境变量只交给前置变更范围检查，全量严格检查不带范围参数且不能吞掉增量失败。输入不合法、Git 范围/仓库身份错误、依赖缺失、实际读取失败及不安全路径等仍是硬失败，不可用 `|| true` 吞掉。报告为零只说明已扫描范围内未发现适用机械问题，不代表设计完备、实现完成或验收通过；只读 Trace ID 查询工具也不代替这些内容检查。

#### 4.0.1 产品功能与专业设计关系的作者核对

1. 按功能/要求的适用义务核对产品声明、Trace ID、专业条款和验证映射，允许多对多；不比较两边文件数量，不为同名配对而新增专业设计文件。
2. 产品适用专题的准确上游可直接指向产品 REQ/SC/AC，或经专业条款继续链接要求声明。AC/专业中间节可用 `Trace refs` 引用已有 ID，逐跳链接其单一声明，无须每节重新声明。既有表头/单元格 Trace 字段、inline-code 标签/值及多个 refs 同样适用；被引条款之外的偶然 ID、泛首页、无关 README/锚点不能代替关系。循环或深度超限不视为成功。 无显式 refs 的专业条款仅核对自身身份和直接准确产品引用，不沿一般专业导航递归；多层间接承接引用已有同一 ID 与准确链，不为此给历史条款新发 ID 或重复声明。
3. 承接产品要求的专业中间层不写产品 N/A；只有工程-only 专题保留 `doc/` 下真实 Markdown 专业规则、手册或缺陷条款等上游 fragment，在承接行或本地条款说明产品 N/A 的具体理由与范围；这不免除专业追踪和验证合同。
4. 产品“未核实/未设计”如实报告缺口，无须伪造设计链接；“部分覆盖”列清已覆盖和剩余义务。“部分覆盖/已覆盖”的每个设计依据应能定位到唯一专业条款，并由其需求—设计关系直接或经准确 AC/专业条款链反查当前功能/要求或同一适用 Trace ID。“已覆盖”由人工核验实际设计覆盖范围，不能只看检查通过。
5. 设计与实现分别核对；`剩余范围` 写清是哪一层的缺口，设计已覆盖但实现未完成时保留实际实现缺口，不强制填“无”。模块根负责 overview 时保持架构/职责/链路/导航；迁移或重排须保留真实承接定位并核对仍适用的旧义务，不能通过删除关系隐藏未完成事项。
6. 修改或删除设计目标时，核对未改产品 PRD 的正向设计引用。core 会将 merge-base 到当前新增的无效依据/功能关系错误按本次变更严格处理；已有相同失效和未改 PRD 的旧字段缺口不因无关变化升级阻断。
7. 运行变更范围检查；需要判断历史缺口时再运行独立全量报告。只对真实变更及受影响关系作结论，不用历史缺口迫使本 PR 全仓回填。机械关系有效不证明功能枚举完整、设计语义充分或验收成功，人工核验结果与未覆盖边界记录在当前 PR。

工程-only 的适用性说明可写在实际承接行或对应本地设计条款中，例如 `产品适用性：N/A；reason=仅维护构建检查且不改变玩家承诺；scope=本设计的构建检查义务`。理由和范围使用真实内容；产品适用性 N/A 与验证方法 N/A 是两件事，不能借前者省略真实验证义务。验证尚未执行可直接写明未核实或未实现及实际缺口，不要求凑齐 reason、scope、owner_role、evidence_ref、re-evaluate 等模板字段。声称已验证时仍须提供本范围的实际证据。


<a id="bounded-semantic-review"></a>
#### 4.0.2 有界人工语义审读方法

本节帮助审读者在明确范围内运用既有规范，不另立内容 authority、处置权限或统一放行材料。职责与裁决沿用[组织规范](doc-structure-standard.design.md#doc-authority-resolution)，检查能证明的范围沿用[验证分配](doc-structure-standard.design.md#doc-validation-boundary)，评审安排仍按[开发流程规范](../workflow/source-of-truth.md#3-验证与评审)。以下是风险导向的阅读方法，不是每篇文档必须补齐的章节、表格或语义评分 CI；一种模块或文档类型的审读经验不能直接宣称覆盖所有类型。

**先固定范围和读法。** 在当前 PR/Task 说明所审版本、模块或问题、文档清单、关键依赖与未覆盖范围。辨认整篇的职责、生命周期和本次实际审查的条款；分别记录核心正文的全文阅读、依赖的局部抽查及未读部分。需要“全量已审”结论时，以声明清单的真实全文阅读和适用义务核对为依据，不能把检索命中或抽查算作全文覆盖。共享专业文档即使全文读过，本次模块之外的领域义务仍可能未核；文件覆盖与语义验收范围分开说明。

游戏设计范围的审读还需按[领域核对方法](#game-design-coverage-maintenance)反查尚未被现有文件表达的义务；有文件、标题或素材样例不能单独证明领域内容完整。

**按职责核对正确性与价值。** 先问文档承担什么决定、约束、操作或追溯责任，再判断正文是否履责。PRD、产品体验设计、系统设计、手册、索引和历史证据不套同一技术模板；可以通过准确引用履责，不重复维护已有专业合同。旧日期、无引用或篇幅只提示继续核查，不直接证明内容无用或应该删除；历史失败和决策理由也有保留价值。无需为每篇新增受众或价值自述。

**区分文句性质，再比较证据。** 将与结论相关的文句辨为规范承诺、当前事实、目标/假设或历史证据，避免用一种性质的材料替代另一种。比较前对齐 scope、profile、版本、环境、阶段与独立义务；窄切片的成功和更宽目标尚未验证可以同时成立。现状偏差沿同版实际路径核对条件和边界，不只搜索名称；替代已采用承诺仍需既有 authority 的明确决策，不能用较新代码、文档或时间戳静默覆盖规范。确认冲突时保留双方准确条款、影响、相关 owner 和裁决出口；条件尚未核实的疑点与确认问题分开。

**核实真实承接，不追求形式齐全。** 按[产品与系统设计关系](system-design-writing-standard.design.md#product-system-design-relations)、[跨层追踪](cross-layer-requirements-traceability.design.md#global-requirement-trace)及[项目记录方法](project-management-record-standard.design.md#跨层要求关联)，逐项追踪实际义务及适用条件，允许多对多、局部承接和有依据的专业原生要求。核对链接条款真正承接了什么、尚缺什么，而不以文件数量、表格行数或 ID 存在判定完成。未找到记录时说明检索范围和未核实部分，不能直接推断业务未实现；无适用义务时说明理由，真实缺口也不能借 N/A 隐去。Task 可直接是 PR，不为每项义务强建活跃 Issue，也不虚构来源身份。

**分别核设计、实现与验收。** 功能状态沿用[既有状态摘要](product-documentation-standard.design.md#feature-design-implementation-status)，审读时区分采用的设计、实际交付与验证结论。证据注明其候选或固定版本、环境、入口、场景、结果和未证范围；代码存在、测试定义、历史运行各有证明范围，均不能独自证明当前全链已通过。按文档实际负责的风险核输入输出、权限、状态、失败恢复、重试、并发与兼容等边界，必要时下钻专业合同，不让证据索引复制完整状态机，也不逼明确的后续候选提前补生产设计。涉及玩家价值时，按[产品内容规范](product-documentation-standard.design.md)核真实选择、成本、反馈和可被验证或反驳的假设；区分事实、假设与判断。未进行相应试玩或观测时，对好玩程度、留存等经验性结论应标明证据不足；仍可提出有依据、可验证的设计风险与假设。

**去重并找到实际修复出口。** 确认问题以足以支持判断的准确原文和对照证据说明位置、范围、影响、已有来源、owner/处理出口及关闭条件，不设固定来源数量；同篇矛盾或断链可能由一个权威来源确证。按共同义务、根因、owner 与关闭条件归并，保留受影响消费者；同症但修复或验收出口不同的事项不强合并。先核已有 Task/PR 的实际目的和终态：文档或研究任务合法关闭不代表业务验收通过，也不因仍有能力缺口就自动重开或另建任务。问题修在既有主责条款并核对受影响关系，不以重复改写下游摘要代替根因修复。没有确认问题是合法结论，不设删改或 finding 配额。

**清理时保全知识与原证据。** 按[长期文档与过程记录的归属](../workflow/source-of-truth.md#information-record-placement)和本手册[过程信息归位](#11-过程信息归位)执行：临时排期、CI 流水与逐轮修复可归实际 Task/PR；原候选、失败、oracle、预算及隔离条件等构成历史运行证据本体，不能因发生在过去就迁走或以新成功覆盖。已采纳决定及理由、兼容边界和未决范围保持可理解、可追溯；迁移核实接收方并保留必要公开路径、锚点与消费者语义。合并、归档、删除和 evidence 留存仍按既有迁移及生命周期规则与授权处理；阅读结论本身不授权这些操作，也不证明其程序已经实测。

记录可以简短，低风险或无问题条款不必逐句展开成表。将文档处置建议、条款待决事项、实际审读范围/结论及设计/实现/验收状态分开表达：保留整篇与局部候选待决可以并存。实际版本、发现、分歧、处置与验证写在当前 PR/Task，长期规范只维护方法，不新增 review ledger，也不恢复已退役的 corpus object、semantic 批准或证据登记绑定。

报告时分清：**已审**是声明范围内有真实阅读及适用关系核对，抽查、未核和不适用可见；**评审有结论**是确认问题及分歧有依据和出口，也允许零问题；**已整改**是获准修订实际完成并核过语义、引用与知识保全；**功能已完成**仍由原合同和实际入口证据判定。文档任务可以在文档义务闭合后完成，同时如实保留业务未证范围。上述用语只是报告边界，不新增工作流状态、通用审批或额外合入条件；机械检查通过不代替任一语义或业务结论。

### 4.1 歧义裁决记录

遇到目录归属、产品/专业权威或例外存续歧义时，在当前 PR 与实际验证记录中写明：观察到的路径/段落、候选分类与理由、涉及的专业权威、建议裁决、裁决 owner、同步文件集、验证命令和 residual risk。领域语义由对应 domain owner 裁决；`repository_health_engineer` 裁定结构一致性；负责人整合实际结果。

裁决落定后按此顺序同步：canonical Design（若规则改变）→ 实际目录 README 与根导航（若入口或例外改变）→ 本手册（仅操作步骤变化时）→ checker/test。最后将实际输出和未解决风险追加到同一 PR 或已有验证记录，避免把裁决另写成新的本地台账。

### 4.2 失败签名分流

| 失败签名 | 先做什么 | 路由 |
| --- | --- | --- |
| 一级目录入口缺失、根导航不可达或路径越界 | 对照实际目录、目录 README 和根 README 的准确 Markdown 链接，修正缺失入口或链接；目录职责和例外由原 README 人工核对 | `repository_health_engineer`；涉及目录业务含义时追加相应 domain owner |
| `project.md` 或 stale project-ledger wording | 区分历史描述与当前鼓励性文案；当前文案改为 Git、PR 与实际 CI 记录 | `repository_health_engineer` |
| missing markdown path 或 README link check | 修复真实入口、引用或退役说明，不添加虚假文件 | 文档所属 domain owner；结构问题由 `repository_health_engineer` |
| product overlay contract | 回到产品模块入口与专业 authority backlink，不能通过增设第五模块规避 | `producer_system_designer`，必要时加对应专业 owner |
| inventory 的 density / age / duplication trigger | 先由 QA 判定证据是否仍有效，再制定聚合、归档或删除复核 | `qa_engineer` + `repository_health_engineer` |

### 4.3 常见错误示例

- 想表达一个短期 UI 样本池，新建 `doc/ui-notes/` 却缺少真实入口或导航：先在其 README 说明用途、维护角色和退出条件，并同步根导航；短期样本池不因此成为正式模块。
- 想追踪产品迁移时，误建本地任务台账或把设计文档与本地执行台账描述为固定配对：把计划、状态和证据写回 Git、PR 与实际 CI 记录，产品目录只保留产品文档。
- 为了让检查通过，把已删除专题的链接换成不存在的 placeholder：改为真实现行 authority 或明确的历史追溯说明。
- evidence 数量超过触发器后，仅在 README 增加更多链接：先发起 QA 有效性与 repository-health 结构复核，再选择后续处置。

## 5. Evidence 生命周期

`qa_engineer` 决定证据有效性与保留语义；`repository_health_engineer` 维护密度、导航和阈值。`doc/testing/evidence/README.md` 规定 count、age 与重复触发器；触发后选择聚合、归档或删除复核，本手册不授权直接批量删除证据。

## 6. 完成检查

- 规则变更已先落入 canonical Design。
- 实际一级目录、目录 README、根 Markdown 导航和例外说明一致。
- 产品层仍只有四个模块入口，且专业权威没有被产品文本取代。
- Git、PR 与实际 CI 记录承载任务、状态与证据；仓库未新增 project ledger。
- 验证输出已附回当前 PR 或已有验证记录，并按需路由 QA/domain review。
