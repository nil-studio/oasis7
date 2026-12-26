# 客户端启动器反馈（当前 authority）

> **职责与承接边界**：玩家反馈与支持入口统一收敛至正式支持路径、Web `viewer` 与链端 `/v1/chain/feedback/submit`；本文记录历史启动器反馈入口（`#7419` 退役的 native launcher 与 `#10571` 退役的 `oasis7_web_launcher` `/api/chain/feedback` 代理边界；现行 `oasis7_game_launcher` 不再暴露 `/api/chain/feedback`）、反馈结果不代签世界成功以及最小诊断脱敏原则。

- 对应设计: `doc/world-simulator/launcher/game-client-launcher-feedback.design.md`
- 历史迁移、验证与 task 状态：GitHub task issue evidence。

## 目标

- 受支持反馈入口提交 `Bug` 或 `Suggestion` 时返回可区分、可诊断的真实结果，且反馈结果不代签可玩性或世界行动成功。
- 链端权威提交入口为 chain runtime `/v1/chain/feedback/submit`（历史 `oasis7_web_launcher` `/api/chain/feedback` 控制面代理已随 #10571 退役），浏览器环境不伪造本地文件保存。
- 自动诊断摘要严格执行最小 allowlist 与凭据/私有路径脱敏保护；本文不新增反馈类型、附件、历史检索、远端遥测、权限模型或 runtime 协议。

## 范围

- 覆盖历史启动器反馈代理边界（已随 #10571 退役）、反馈结果不代签世界事实语义与最小诊断保护原则。
- 不覆盖 feedback 网络的底层规则、反馈检索、附件、世界状态或视觉方案；这些变化需由对应专题和专业角色另行授权。

## 当前合同

| 入口 | 当前行为 | 成功/失败结果 | 边界 |
| --- | --- | --- | --- |
| native launcher（历史范围，已随 #7419 退役） | 原桌面主面板 `反馈 / Feedback` 打开独立窗口；字段为类别、标题、描述、输出目录 | 原路径仅在链已 `Ready` 时尝试远端提交；成功呈现 `feedback_id/event_id`，远端失败时保存本地 JSON 并保留可诊断失败信息 | 已随 #7419 移除且不恢复本地写入；原门控在链禁用或未就绪时拒绝提交且不写本地包 |
| Web launcher（历史范围，已随 #10571 退役） | 原 Web 启动器反馈窗口校验草稿并请求 `/api/chain/feedback` 代理至 runtime 提交 | 显示结构化成功、校验或代理失败结果；失败后可继续重试 | 已随 #10571 移除（现行 `oasis7_game_launcher` 不提供 `/api/chain/feedback`）；浏览器不落本地反馈包 |

反馈内容只包含必要文本和已有最小诊断上下文；不得把 LLM 凭据或其他敏感配置写入反馈包或代理请求。

<a id="feedback-diagnostic-minimum"></a>
### 最小自动诊断与保护范围

- `launcher_config` 是显式 allowlist 的诊断摘要，只收录获准的布尔值、枚举值和有界数值；不是完整配置备份。凭据、provider URL 和私有路径不得进入该摘要。
- 自动日志只取最近 200 行，保护已配置的敏感值以及可识别的凭据/私有路径形式，同时保留安全诊断。空格分隔的 CLI 凭据、带引号且含空格的绝对私有路径必须纳入对应回归；不能因值不在当前配置里就忽略可识别凭据。
- 清洗执行保持有界。达到扫描上限时，未经保护的余下内容必须整体遮蔽或舍弃，不能原样写入报告。短配置值的替换不能逐字符损坏非敏感诊断或已有脱敏标记；对无法安全区分的片段保持保护，不用放出敏感值换取可读性。
- 自动清洗保证只覆盖自动诊断；用户手工标题/描述、任意未知秘密格式不在保证内。不扩展为通用秘密发现、遥测或新的反馈协议。

[#4406](https://github.com/nil-studio/oasis7/issues/4406)（及 [#4340](https://github.com/nil-studio/oasis7/issues/4340)）下的历史 F1–F5 项中，独立 native egui 反馈窗口与本地文件回落路径已随 #7419 移除，不再作为当前 `main` 实现或待恢复入口（不恢复 native 本地写入）。现行有效范围保留最小诊断披露、失败可见以及 Web 代理/链端提交通道；后端单测不代替真实用户验收。

<a id="feedback-local-file-identity"></a>
### 本地反馈文件不覆盖（历史 native 回落规范，已随 #7419 退役）

本节原用于旧 egui native 客户端（`oasis7_client_launcher`）在 Ready 后远端失败时的本地文件回落（F5）；该 native 桌面客户端已随 #7419 移除，不再恢复本地文件写入。若未来重新引入本地文件回落表面，须重新核验独占创建、不覆盖既有反馈及失败不误报约束。

## 接口 / 数据

- 链端提交入口：`/v1/chain/feedback/submit`；成功结果可包含 `feedback_id` 与 `event_id`。
- 历史 Web 启动器代理入口（已随 #10571 退役）：原 `oasis7_web_launcher` 曾通过 `/api/chain/feedback` 代理上述 runtime `/v1/chain/feedback/submit` 接口（现行 `oasis7_game_launcher` 不暴露该代理路由，`oasis7_hosted_access` 仅保留路由策略分类条目）。
- 历史本地回落包结构（已退役，仅作历史参考）：原 native 路径承载 `kind`、`title`、`description`、`created_at`、最小 allowlist 的 `launcher_config` 与至多 200 行受保护的 `recent_logs`。

## 已知限制与不作出的承诺

- 现行 Web 代理不提供本地文件回落；链禁用、未就绪或代理失败必须如实展示失败状态，不得将 Web 失败误报为本地已保存。
- 现有链状态门控可以阻止提交；本文不声称已实现“禁用 CTA 的就地修复/下一步引导”。该体验改进若要推进，必须另立有视觉交互与控制边界复核的专题。
- 最小披露与脱敏目标合同不因文档整合自动转为已验证通过；后端单测不能替代真实用户/浏览器验收。

## 风险

- 链禁用、未就绪或代理失败会阻断提交通道；结果必须保持可诊断，且不能误报成功或本地已保存。
- 若实现变更未同步更新权威文档，会重新造成 authority 漂移。

## 验收与追溯

- 确定性合同：`npm --prefix crates/oasis7_viewer run test:feedback-contract` 只覆盖 Viewer feedback mapping，不替代 launcher Web 代理/链端闭环或真实用户验收。
- 现行后端回归按受影响实现路径执行 `env -u RUSTC_WRAPPER cargo test -p oasis7_launcher_backend --bin oasis7_game_launcher -- --nocapture`（旧 `oasis7_client_launcher` 命令已随 #7419 移除，旧 `oasis7_web_launcher` 命令已随 `#10571` 退役，不再作为当前 `main` 入口）；可见变更另按 `testing-manual.md` S6 采集浏览器证据。
- 迁移追溯：三个 2026-03 源三件套已删除；使用 Git 与历史任务记录追溯。Web parity 的现有专业专题仍按其当前路径维护。
