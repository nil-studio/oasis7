<!-- 规则见 [PR 描述要求](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/workflow/source-of-truth.md#pr-description) 与 [切片及熔断规范](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/workflow/pr-slicing-and-circuit-breaker.md)；简单变更可合并相邻栏目，删除无关可选节。 -->

## Boundary Metadata (Machine-Checked)

- Slice-Type: <!-- Dark | Adapter | Cutover | Bugfix | Docs | Chore | CI-Release -->
- Allowed-Crates: <!-- comma-separated crates locked at Draft creation, or 'none' for docs/scripts -->
- Active-Path-Impact: <!-- None (Unwired / Additive Only) OR exact entrypoints/routes changed -->
- Related-Issue: <!-- #issue_number -->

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

<!-- 按[追踪规范](https://github.com/nil-studio/oasis7/blob/main/doc/engineering/doc-governance/cross-layer-requirements-traceability.design.md)填写 O7-REQ-<uuid>；纯工程/内部重构的 Dark | Adapter | Cutover 切片请显式填写 N/A (<engineering-only reason>) 以满足边界门禁，Docs | Chore | Bugfix 不涉及时可填 N/A 或删除本节。 -->
- Trace refs, requirement declaration and applicable design links:
- Scope covered by this PR, validation and remaining work:
