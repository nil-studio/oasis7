# PR 边界默认配置，由 scripts/check-pr-boundaries.sh source，不作为独立命令运行。
# 权威说明：doc/engineering/workflow/pr-slicing-and-circuit-breaker.md 第 2、3 节。
# 修改默认值时同步权威说明；回归测试检查说明和实际门禁。
# ${VAR:-default} 保留既有环境覆盖行为：未设置或为空时使用默认值。

# 单 PR 涉及的 workspace crate 数量上限；声明白名单和实际改动均受约束。
MAX_CRATES="${MAX_CRATES:-6}"
# 架构环跨度为 max_ring - min_ring；2 表示最多覆盖 3 个相邻环，禁止 L0 到 L3。
MAX_RING_SPAN="${MAX_RING_SPAN:-2}"

# 分支落后基线的提交数超过下列阈值时分别提示、加强提示；仅警告，不阻断。
WARN_BEHIND_COMMITS="${WARN_BEHIND_COMMITS:-60}"
STRONG_WARN_BEHIND_COMMITS="${STRONG_WARN_BEHIND_COMMITS:-150}"

# 各切片的有效新增行 + 删除行硬上限，按门禁规则剔除锁文件与静态 Fixture。
# Dark：未接入活跃入口的暗代码；Adapter：保持旧链路可用的兼容适配。
MAX_LOC_DARK="${MAX_LOC_DARK:-4000}"
MAX_LOC_ADAPTER="${MAX_LOC_ADAPTER:-3000}"
# Cutover：入口/状态机接线与退役收口；Bugfix：独立修补。
MAX_LOC_CUTOVER="${MAX_LOC_CUTOVER:-600}"
MAX_LOC_BUGFIX="${MAX_LOC_BUGFIX:-2000}"
# Docs 与 Chore 共用上限；类型的允许范围仍由切片规范约束。
MAX_LOC_CHORE="${MAX_LOC_CHORE:-4800}"
# CI-Release：独立基础包版本化发布/回滚原子切换切片上限。
MAX_LOC_CI_RELEASE="${MAX_LOC_CI_RELEASE:-4800}"

# Phase 4 Step 4.1 -> Step 4.2 五类 CI 控制面只读锁单行切流开关（"off" | "advisory" | "blocking"）。
# Step 4.1 强制锁定为 "advisory"（仅输出 [ADVISORY][CI-CONTROL-PLANE-LOCK] 诊断，不阻断任何非 CI-Release PR）；
# 待离线回灌、Hosted 终验与 Advisory 试运行零误拦确认后，由独立 Step 4.2 Cutover PR 单行切为 "blocking"。
CI_CONTROL_PLANE_LOCK_DEFAULT_MODE="blocking"

# 跨层 O7-REQ-* Trace-Refs 检查开关（"off" | "advisory" | "blocking"）。
# 非法 O7-REQ-* UUID 格式、保留示例 ID 及未在 doc/ 正式声明的 O7-REQ-* 始终硬阻断；
# Dark/Adapter/Cutover 必须引用至少一个已在 doc/ 声明的 O7-REQ-*（不支持 N/A 豁免，默认硬阻断；仅应急可通过参数或环境变量回退 advisory/off）。
TRACE_REFS_GATE_DEFAULT_MODE="blocking"
