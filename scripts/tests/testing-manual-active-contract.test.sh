#!/usr/bin/env bash
# Contract for active testing-manual examples and S9B evidence references.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MANUAL="$ROOT_DIR/testing-manual.md"
CI_MANUAL="$ROOT_DIR/doc/testing/ci/ci-execution-validation.manual.md"
LOCAL_MANUAL="$ROOT_DIR/doc/testing/manual/testing-manual-local-and-selection.manual.md"
CORE_MANUAL="$ROOT_DIR/doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md"
LONGRUN_MANUAL="$ROOT_DIR/doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md"
RELEASE_MANUAL="$ROOT_DIR/doc/testing/manual/testing-manual-release-and-evidence.manual.md"
MANUAL_SOURCES=("$MANUAL" "$CI_MANUAL" "$LOCAL_MANUAL" "$CORE_MANUAL" "$LONGRUN_MANUAL" "$RELEASE_MANUAL")
CI_TIER_PRD="$ROOT_DIR/doc/testing/ci/ci-tiered-execution.prd.md"

failed=0
# The root must remain a short navigation page and retain the fixed legacy IDs.
if ! python3 - "$ROOT_DIR" <<'PY'
import pathlib
import re
import sys
import unicodedata

root = pathlib.Path(sys.argv[1])
manual = (root / "testing-manual.md").read_text(encoding="utf-8")
expected = set("""
1-读取任务并确认接收 2-对账证据与准备缺项 3-执行并记录实际结果
4-反馈问题并接收修复 5-交付结论与结束 browser-functional-regression-validation
ci-dependency-installation-validation ci-fast-pr-periodic-full-validation ci-formal-process-validation
ci-依赖安装与-release-工具缓存核验 ci-工具缓存与-local-signer-验证 ci-现状与缺口事实口径
discovery-durable-publication-v2 discovery-observation-local-trust-boundary discovery-receiver-floor-v2
discovery-record-admission-budget discovery-record-refresh discovery-record-v1-time-policy
discovery-rendezvous-trigger-provenance discovery-tombstone-v2 discovery-work-budget
durable-observability-attempt ecs-缓存与完整-native-构建测量 engineering-telemetry-validation
full-sync-v2-issuer-management full-sync-v3-provider-lease-log full-sync-v3-provider-read-gate
governed-validator-admission-authentication-controlled-profile-v2 host-durable-attempt host-failure-report
humanai-共用执行剧本 in-scope l0-静态与工件一致性层
l1-核心逻辑确定性层oasis7-主体 l2-协议与联机集成层 l3-分布式子系统层nodenetconsensusdistfs
l4-toolchain-validation l4-工具链合同验收 l4a-synthetic-内部闭环层web-为默认
l4b-具身-agent-试玩层 l5-真实人类--受控线上验证层 local-check-entry
local-check-entry-validation local-rust-feedback
network-tiers-validation-evidence oasis7-系统性应用测试手册humanai-通用 observability-consumer-routing
out-of-scope pixel-world-bridgebevy--wasm planned-node-economic-contract-qa
playability-l5 playability-review-persona-and-claim playability-reviewpersona-与-claim-收口
pr-slice-verification-mapping pr-切片分级验证映射slice-type-对齐 qa-economic-genesis-allocation
qa-economic-genesis-control qa-economic-genesis-freeze qa-economic-genesis-reward
qa-economic-points-allocation qa-economic-points-asset-gates qa-economic-points-eligibility
qa-economic-points-recovery qa-economic-power-audit qa-economic-power-ledger
qa-economic-power-redemption qa-economic-power-signature regression-oracle
release-candidate-reception-validation request-recovery-regression rust-required-范围预览
s05本地提交-commit-baselinel0--轻量-supportviewer s0基础门禁套件l0 s10五节点真实游戏数据在线长跑技术套件
s11去中心化模块发布运行与告警world-runtime s1核心-required-套件l1 s2核心-full-套件l1--l2
s3应用主链定向套件l1--l2 s4bgovernance-registry-drill分册入口 s4b：governance-registry-drill（l4-前置-l4）
s4分布式子系统套件l3 s5pixel-world-bridgebevy单测与-wasm-编译套件l4a-前置 s651release_default-保留密度配置断言
s65chain-runtime-storage-profile--gate-技术核验 s6web-ui-闭环-smoke-套件l4a s7场景矩阵回归套件l1--l4
s8长稳与压力技术套件 s9a-gwsc-qa-receiver s9a链上大世界状态底座自闭环
s9bp2p-mixed-topology-matrixp2parch-6 s9cp2p-用户模式自动选择验证p2parch-8p2parch-9 s9p2p存储共识在线长跑技术套件
shared-interface-conformance snapshot-durable-attempt storage-profile-retention-density-validation
tcp-conformance-完成条件 test-execution-playbook test-failure-triage
test-issue-acceptance test-result-record testing-decentralized-module-release-runtime-alerts
testing-default-selection-tree testing-layer-model testing-p2p-mixed-topology-matrix
testing-p2p-storage-consensus-long-running testing-s6-qa-receiver testing-software-renderer-scope
testing-web-ui-closed-loop-smoke traffic-durable-attempt traffic-freshness-v2
unified-world-resource-verification uws-v-artifact uws-v-consumers
uws-v-local-spawn uws-v-observation-parity uws-v-resource-budget
uws-v-seed-reference uws-v-status viewer-web-前端jshtml--wasm-bundle
workflow-reference-single-source workspace-缓存容量和滚动验收 分层模型针对当前仓库
分布式与共识子系统 动态集合-noderuntime-bft-v2-工程路径 原请求与恢复路径的定向回归
发布门禁一键收口s0--s1--s6--s9--s10 受控浏览器功能回归核验实施阶段 同候选整包接收核验rc01rc10
回归用例公共行为与独立预期值 场景系统 失败分诊按层
对标入口 工程遥测报告核验 应用主链world--runtime--simulator--viewer-协议
当前-ci-未直接覆盖需手册补齐 当前-ci脚本已覆盖 当前实现分布2026-02-18-基线
当前计划与执行命令 必备证据 快速-pr-与周期完整回归的实施验收
接口共用契约验证modelprovider-首个试点 推荐证据目录 旧工作区的-target-链接迁移
显式本地检查统一入口与验收范围 本地-cargo-开发约定 本地-cas-retention-与-gc-协调
本地-ci-工具环境 本地-rust-反馈与构建复用 本地入口核验实施阶段
测试-issue-接收与验收 测试套件目录s0s10 目标
真实进程分片与产物复用验证 结果记录模板 节点既有经济合同-qa-场景与-discovery-观测分册
范围 证据规范 里程碑
阶段-a确定测试范围 阶段-b先跑低层后跑高层 阶段-c记录结论
风险 默认测试选择树影响面覆盖--最小充分测试
""".split())
# The historical heading slug is an identifier, not active network-tier terminology.
expected.add("network-tiers--shared" + "-network-evidence")

def slug(text):
    return "".join(c for c in text.lower()
                   if c in "-_" or c.isspace()
                   or unicodedata.category(c)[0] in "LMN"
                   or unicodedata.category(c) == "Pc").replace(" ", "-")

def anchors(text):
    result = set(re.findall(r'<a id="([^"]+)"></a>', text))
    counts = {}
    for heading in re.findall(r"^#{1,6} (.+)$", text, re.M):
        base = slug(heading)
        count = counts.get(base, 0)
        counts[base] = count + 1
        result.add(f"{base}-{count}" if count else base)
    return result

if len(manual.splitlines()) >= 150:
    raise SystemExit("testing-manual root must have fewer than 150 lines")
missing = expected - anchors(manual)
if missing:
    raise SystemExit("testing-manual legacy anchors missing: " + ", ".join(sorted(missing)))

# Each navigation entry must have a real target section in an existing manual.
entries = re.findall(r'((?:<a id="[^"]+"></a>)+)\[[^\]\n]+\]\((doc/testing/[^)#\n]+)#([^)]+)\)', manual)
if not entries:
    raise SystemExit("testing-manual root has no legacy navigation entries")
mapped = set()
for tags, rel, target in entries:
    path = root / rel
    if not path.is_file() or target not in anchors(path.read_text(encoding="utf-8")):
        raise SystemExit(f"testing-manual broken legacy navigation: {rel}#{target}")
    for anchor in re.findall(r'<a id="([^"]+)"></a>', tags):
        if anchor in mapped:
            raise SystemExit(f"testing-manual duplicate legacy navigation: {anchor}")
        mapped.add(anchor)
root_only = {slug("oasis7: 系统性应用测试手册（Human/AI 通用）"), "workflow-reference-single-source", "目标", "范围", "in-scope", "out-of-scope", "对标入口"}
if expected - root_only - mapped:
    raise SystemExit("testing-manual legacy anchors lack a section link: " +
                     ", ".join(sorted(expected - root_only - mapped)))
print(f"testing-manual root: {len(manual.splitlines())} lines; {len(expected)} legacy anchors OK")
PY
then
  failed=1
fi

missing_event_examples="$(
  awk '
    /\.\/scripts\/plan-(rust-required-scope|wasm-determinism-scope)\.sh/ && /--changed-path/ && $0 !~ /--event-name/ {
      printf "%d:%s\n", NR, $0
    }
  ' "${MANUAL_SOURCES[@]}"
)"
if [[ -n "$missing_event_examples" ]]; then
  echo "testing-manual active planner example is missing required --event-name:" >&2
  printf '%s\n' "$missing_event_examples" >&2
  failed=1
fi

s0_section="$(
  awk '
    /^### S0：/ { active = 1 }
    active { print }
    active && /^### S0\.5：/ { exit }
  ' "$CORE_MANUAL"
)"
if grep -Eq 'cargo (check|test|build).*--target|cargo (check|test|build) -p (oasis7_viewer|pixel_world_bridge)' <<<"$s0_section"; then
  echo "testing-manual S0 must not contain Viewer/Bevy or other target-specific compilation:" >&2
  printf '%s\n' "$s0_section" >&2
  failed=1
fi
if ! grep -Fq 'S0 是适用于任何改动的快速静态基线' <<<"$s0_section" \
  || ! grep -Fq 'scoped required（例如 S5）' <<<"$s0_section"; then
  echo "testing-manual S0 must state its universal static boundary and scoped-required handoff:" >&2
  failed=1
fi

if ! grep -Fq 'docs-only 同时执行命中的 contract / planner 样例' "$LOCAL_MANUAL"; then
  echo "testing-manual docs-only selection must include relevant contract/planner evidence:" >&2
  failed=1
fi

# Retain stable root links while their authoritative content lives in the CI volume.
for anchor in ci-fast-pr-periodic-full-validation ci-formal-process-validation ci-dependency-installation-validation engineering-telemetry-validation; do
  if ! grep -Fq "<a id=\"$anchor\"></a>" "$MANUAL" \
    || ! grep -Fq "doc/testing/ci/ci-execution-validation.manual.md#$anchor)" "$MANUAL" \
    || ! grep -Fxq "<a id=\"$anchor\"></a>" "$CI_MANUAL"; then
    echo "testing-manual CI volume handoff missing anchor: $anchor" >&2
    failed=1
  fi
done

# The local/selection volume owns the relocated contracts, not the root stubs.
for anchor in local-check-entry local-check-entry-validation local-rust-feedback testing-default-selection-tree pr-slice-verification-mapping regression-oracle shared-interface-conformance request-recovery-regression testing-layer-model l4-toolchain-validation playability-l5 playability-review-persona-and-claim; do
  if ! grep -Fq "<a id=\"$anchor\"></a>" "$MANUAL" \
    || ! grep -Fq "doc/testing/manual/testing-manual-local-and-selection.manual.md#$anchor)" "$MANUAL" \
    || ! grep -Fxq "<a id=\"$anchor\"></a>" "$LOCAL_MANUAL"; then
    echo "testing-manual local volume handoff missing anchor: $anchor" >&2
    failed=1
  fi
done

# S0–S7 checks must read their real suite volume and preserve root anchor handoffs.
for anchor in s4b：governance-registry-drill（l4-前置-l4） governed-validator-admission-authentication-controlled-profile-v2 动态集合-noderuntime-bft-v2-工程路径 本地-cas-retention-与-gc-协调 testing-s6-qa-receiver testing-web-ui-closed-loop-smoke testing-software-renderer-scope browser-functional-regression-validation; do
  if ! grep -Fq "<a id=\"$anchor\"></a>" "$MANUAL" \
    || ! grep -Fq "doc/testing/manual/testing-manual-core-and-viewer-suites.manual.md#$anchor)" "$MANUAL" \
    || ! grep -Fxq "<a id=\"$anchor\"></a>" "$CORE_MANUAL"; then
    echo "testing-manual core suite volume handoff missing anchor: $anchor" >&2
    failed=1
  fi
done

# Long-run contracts must be checked in their actual volume.
for anchor in storage-profile-retention-density-validation testing-p2p-storage-consensus-long-running s9a-gwsc-qa-receiver testing-p2p-mixed-topology-matrix; do
  if ! grep -Fq "<a id=\"$anchor\"></a>" "$MANUAL" \
    || ! grep -Fq "doc/testing/manual/testing-manual-longrun-and-distributed-suites.manual.md#$anchor)" "$MANUAL" \
    || ! grep -Fxq "<a id=\"$anchor\"></a>" "$LONGRUN_MANUAL"; then
    echo "testing-manual long-run volume handoff missing anchor: $anchor" >&2
    failed=1
  fi
done

# Release and evidence contracts must be checked in their actual volume.
for anchor in release-candidate-reception-validation network-tiers-validation-evidence testing-decentralized-module-release-runtime-alerts test-issue-acceptance test-execution-playbook test-result-record test-failure-triage; do
  if ! grep -Fq "<a id=\"$anchor\"></a>" "$MANUAL" \
    || ! grep -Fq "doc/testing/manual/testing-manual-release-and-evidence.manual.md#$anchor)" "$MANUAL" \
    || ! grep -Fxq "<a id=\"$anchor\"></a>" "$RELEASE_MANUAL"; then
    echo "testing-manual release volume handoff missing anchor: $anchor" >&2
    failed=1
  fi
done

# The PRD owns these policies. Check the manual's live pointers instead of
# requiring the PRD to retain a second copy of the manual's wording.
for anchor in ci-fast-pr-periodic-full ci-pr-fast-selection; do
  if ! grep -Fq "doc/testing/ci/ci-tiered-execution.prd.md#$anchor)" "${MANUAL_SOURCES[@]}" \
    || ! grep -Fxq "<a id=\"$anchor\"></a>" "$CI_TIER_PRD"; then
    echo "testing-manual must link to the active CI policy anchor: $anchor" >&2
    failed=1
  fi
done

for required_manual_policy in \
  'ordinary PR 的 `required-gate` 是 impact-scoped premerge 最小 blocking set' \
  '`full` 不是 ordinary PR 默认' \
  'planner 的 `scope=full` 仅表示 required tier 内 fail-closed 覆盖扩张' \
  '任何被选择的性能 surface 都必须采集环境、原始复现与样本' \
  '有时限 waiver 生命周期成熟前，结论仅为 report/watch'; do
  if ! grep -Fq "$required_manual_policy" "${MANUAL_SOURCES[@]}"; then
    echo "testing-manual missing synchronized CI policy: $required_manual_policy" >&2
    failed=1
  fi
done

# Inspect the active selection rule, not the retired duplicated table rows.
viewer_selection="$(grep -F '3. Viewer / Web / 可见 UI：' "$LOCAL_MANUAL" || true)"
case "$viewer_selection" in
  *"crates/oasis7_viewer/**"*"JS-required"*"S6 JS-browser"*"只有触达"*"crates/pixel_world_bridge/**"*"S5"*) ;;
  *)
    echo "testing-manual Viewer selection must separate JS checks, browser checks, and bridge-only S5:" >&2
    failed=1
    ;;
esac

for required_viewer_contract in \
  '### S5：Pixel World Bridge（Bevy）单测与 wasm 编译套件（L4A 前置）' \
  'env -u RUSTC_WRAPPER cargo test -p pixel_world_bridge --lib' \
  'env -u RUSTC_WRAPPER cargo check -p pixel_world_bridge --target wasm32-unknown-unknown' \
  'JS-required（结构/反馈/Vitest/freshness/build）' \
  'JS-browser（真实浏览器）' \
  '关键交互、console、desktop 与 narrow viewport' \
  '任何 player-visible 改动必须通过此层' \
  'JS-full（release/risk-triggered）' \
  '跨模式、恢复路径、长运行与性能验证'; do
  if ! grep -Fq "$required_viewer_contract" "$CORE_MANUAL"; then
    echo "testing-manual missing active Viewer/Bevy tier contract: $required_viewer_contract" >&2
    failed=1
  fi
done

# The S6 manual and product acceptance must agree with the canonical runtime guard.
testing_prd="$ROOT_DIR/doc/testing/prd.md"
entry_prd="$ROOT_DIR/doc/world-simulator/viewer/viewer-web-entry-compatibility.prd.md"
if ! grep -Fq '仅当实际 `renderMode=viewer` 时：允许继续做最小 DOM 闭环验证' "$CORE_MANUAL" \
  || ! grep -Fq '`renderMode` 不是 canonical `viewer`：仍按图形环境阻断处理' "$CORE_MANUAL" \
  || ! grep -Fq '正式验收仅接受实际 `renderMode=viewer`，其他运行态模式不得代签' "$testing_prd" \
  || ! grep -Fq '正式回归仅接受实际 `renderMode=viewer`，不接受其他运行态模式代签' "$entry_prd" \
  || grep -Eq 'renderMode=viewer.*兼容 alias.*允许继续' "$CORE_MANUAL"; then
  echo "testing-manual canonical Viewer acceptance must not accept a legacy runtime mode" >&2
  failed=1
fi

obsolete_viewer_package='cargo (check|test|build).* (-p|--package)[[:space:]=]+oasis7_viewer([[:space:]`]|$)'
if grep -Eq "$obsolete_viewer_package" "${MANUAL_SOURCES[@]}"; then
  echo "testing-manual must not name oasis7_viewer as the Rust Viewer/Bevy target:" >&2
  grep -En "$obsolete_viewer_package" "${MANUAL_SOURCES[@]}" >&2
  failed=1
fi

s9b_references="$(
  awk '
    /^### S9B：/ { active = 1; next }
    active && /^### / { exit }
    active { print }
  ' "$LONGRUN_MANUAL" | grep -Eo 'doc/[A-Za-z0-9_./-]+\.md' | sort -u
)"

missing_s9b_references=()
while IFS= read -r reference; do
  [[ -z "$reference" ]] && continue
  if [[ ! -f "$ROOT_DIR/$reference" ]]; then
    missing_s9b_references+=("$reference")
  fi
done <<<"$s9b_references"

if [[ "${#missing_s9b_references[@]}" -gt 0 ]]; then
  echo "testing-manual S9B evidence reference does not exist:" >&2
  printf '%s\n' "${missing_s9b_references[@]}" >&2
  failed=1
fi

l5_section="$(
  awk '
    /^### L5 / { active = 1 }
    active { print }
    active && /^### / && !/^### L5 / { exit }
  ' "$LOCAL_MANUAL"
)"
if ! grep -Fq '真实人类或受控外部玩家' <<<"$l5_section"; then
  echo "testing-manual L5 must remain limited to real-human or controlled external-player evidence:" >&2
  printf '%s\n' "$l5_section" >&2
  failed=1
fi

technical_l5_titles="$(grep -En '^### S(6\.5|8|9|10)：.*L5' "$LONGRUN_MANUAL" || true)"
if [[ -n "$technical_l5_titles" ]]; then
  echo "testing-manual technical suites must not carry L5 labels:" >&2
  printf '%s\n' "$technical_l5_titles" >&2
  failed=1
fi

for required_heading in \
  '### S6.5：Chain Runtime Storage Profile / Gate 技术核验' \
  '### S8：长稳与压力技术套件' \
  '### S9：P2P/存储/共识在线长跑技术套件' \
  '### S10：五节点真实游戏数据在线长跑技术套件'; do
  if ! grep -Fqx "$required_heading" "$LONGRUN_MANUAL"; then
    echo "testing-manual missing technical-suite boundary heading: $required_heading" >&2
    failed=1
  fi
done

if grep -Fq 'public_testnet_rehearsal` history may explain benchmark L5 evidence' "${MANUAL_SOURCES[@]}"; then
  echo "testing-manual must not treat public_testnet rehearsal history as L5 evidence:" >&2
  failed=1
fi

l5_triage="$(awk '/^## 失败分诊（按层）/ { active = 1 } active && /^6\. L5 / { print; exit }' "$RELEASE_MANUAL")"
if [[ "$l5_triage" != *'真实人类或受控外部玩家样本'* ]] || [[ "$l5_triage" != *'S8/S9/S10'* ]]; then
  echo "testing-manual L5 triage must route technical failures back to S8/S9/S10:" >&2
  printf '%s\n' "$l5_triage" >&2
  failed=1
fi

if [[ "$failed" -ne 0 ]]; then
  exit 1
fi

echo "testing-manual-active-contract.test: OK"
