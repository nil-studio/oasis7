<!-- 规则见 [PR 描述要求](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/workflow/source-of-truth.md#pr-description) 与 [切片及熔断规范](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)；简单变更可合并相邻栏目，删除无关可选节。 -->

## Boundary Metadata (Machine-Checked)

<!-- PR Title (non-bot PRs): `<type>(<scope>): [Slice: <Slice-Type>] <english summary>` or `[Slice: <Slice-Type>] <english summary>`, matching Slice-Type below. -->
- Slice-Type: <!-- Dark | Adapter | Cutover | Bugfix | Docs | Chore | CI-Release -->
- Allowed-Crates: <!-- comma-separated crates locked at Draft creation, or 'none' for docs/scripts -->
- Active-Path-Impact: <!-- None (Unwired / Additive Only) OR exact entrypoints/routes changed -->
- Related-Issue: <!-- #issue_number -->
- Trace-Refs: <!-- Required for Dark | Adapter | Cutover: at least one declared product or professional doc/ O7-REQ-<uuid> (N/A not allowed on business slices; omit or N/A only for Docs | Chore | Bugfix | CI-Release) -->

## 问题与目的（Scope Contract & Summary）

- **In-Scope:**
- **Out-of-Scope (Non-Goals):**

## 本次改动与结果

<!-- 说明具体行为/规则/设计变化及当前实现状态，文件清单不能代替说明。 -->
- Planned-Slice: <!-- PR k/N（对应原 Issue checklist 条目）或 N/A；终态 [Slice: Cutover]（非 k < N）会由边界门禁校验所触碰 crate 内关联单 // dark: #<issue> 已退场。实际合入且验收满足后才勾选原 Issue checklist。 -->

## 验证结果（`testing-manual.md`）

<!-- 列出受测版本、可复跑命令、预期与实际结果及未覆盖项；详细日志放评论或折叠块。 -->
- [ ] `./scripts/check-pr-boundaries.sh` passed locally
- Commands executed & results:
  - ``

## 重要风险与剩余事项（适用时）

<!-- 仅保留影响审阅/交付判断的事项，按[前置事实与剩余承接](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/workflow/source-of-truth.md#decomposition-evidence-and-remainder)注明剩余验收承接；无则删除本节。 -->

## Requirement trace (when applicable)

<!-- Dark | Adapter | Cutover 必须在上方 Trace-Refs 填写已在 doc/ 正式声明的产品或专业要求 O7-REQ-<uuid>（不支持 N/A 豁免），并在此补充对应要求声明、适用设计锚点与本次承接边界；Docs | Chore | Bugfix | CI-Release 不涉及跨层要求时可删除本节。详见[追踪规范](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md)；Epic 或末棒业务切片关单收口时按[开发流程规范 §5](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/workflow/source-of-truth.md#5-交付状态与清理)跟进收尾 `[Slice: Docs]` 状态卡对账。 -->
- Trace refs, requirement declaration and applicable design links:
- Scope covered by this PR, validation and remaining work:
