import { For, Show } from "solid-js";
import { tr } from "./viewer_i18n.js";
import { localizeGameplayProseText } from "./viewer_gameplay_snapshot_i18n.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { JsonBlock, MetricCard } from "./viewer_ui_cards.jsx";
import { RecoveryOptionComparisonPanel, formatRecoverySummaryForLocale } from "./recovery_option_comparison_panel.jsx";

const PLACEHOLDER_SLOT_RE = /^(等待|待发布|待提交|待回执|待验证|未验证|恢复可行性未知|尚未|暂无|waiting\b|unverified\b|not published\b|not submitted\b|recovery feasibility unknown\b|n\/a\b|-+$)/i;

const ATTRACTION_VERDICT_ZH = {
  unverified: "待验证",
  verified: "已验证",
  progression_pass_but_attraction_weak: "推进达标 · 首局反馈偏弱",
  attraction_evidence_present: "首局吸引力证据齐备",
  attraction_watch: "吸引力持续观察",
  agency_weakened: "玩家能动性受阻",
};

const ATTRACTION_VERDICT_EN = {
  unverified: "Unverified",
  verified: "Verified",
  progression_pass_but_attraction_weak: "Progression pass · early loop weak",
  attraction_evidence_present: "Attraction evidence present",
  attraction_watch: "Attraction watch",
  agency_weakened: "Player agency constrained",
};

const PROOF_TOKEN_ZH = {
  available: "可用",
  unavailable: "不可用",
  unverified: "未验证",
  verified: "已验证",
  blocked: "受阻",
  unknown: "待确认",
  throughput_only: "仅产能扩充",
  grind_only: "纯重复刷取",
  recoverable_capability: "可恢复能力",
  reusable_infrastructure: "可复用设施",
  negotiable_position: "可议价优势",
  supply_resilience: "补给韧性",
  logistics_reach: "物流覆盖",
  recipe_unlock: "配方解锁",
  automation_delegation: "自动化委派",
  "等待 leverage_class / anti-grind truth": "等待杠杆类型与反刷验证数据",
  "grind_only 风险已触发": "纯重复刷取风险已触发",
};

function localizeSingleProofSegmentZh(rawSegment, locale) {
  const trimmed = String(rawSegment || "").trim();
  if (!trimmed) return rawSegment;
  if (PROOF_TOKEN_ZH[trimmed]) return PROOF_TOKEN_ZH[trimmed];
  const lower = trimmed.toLowerCase();
  if (PROOF_TOKEN_ZH[lower]) return PROOF_TOKEN_ZH[lower];
  const repeatMatch = trimmed.match(/^repeat=(\d+)$/i);
  if (repeatMatch) return `重复 ${repeatMatch[1]} 次`;
  return localizeGameplayProseText(trimmed, locale) || trimmed;
}

function localizeProofFieldForDisplay(value, locale) {
  if (typeof value !== "string" || !value.trim()) return value;
  const isZh = String(locale || "").toLowerCase().startsWith("zh");
  if (!isZh) return value;
  const trimmed = value.trim();
  if (PROOF_TOKEN_ZH[trimmed]) return PROOF_TOKEN_ZH[trimmed];
  if (trimmed.includes(" -> ")) {
    return trimmed
      .split(" -> ")
      .map((part) => localizeSingleProofSegmentZh(part, locale))
      .join(" → ");
  }
  if (trimmed.includes(" · ")) {
    return trimmed
      .split(" · ")
      .map((part) => localizeSingleProofSegmentZh(part, locale))
      .join(" · ");
  }
  return localizeSingleProofSegmentZh(trimmed, locale);
}

export function isPublishedProofSlot(value) {
  if (!value) return false;
  if (typeof value !== "string") return true;
  const trimmed = value.trim();
  if (!trimmed) return false;
  return !PLACEHOLDER_SLOT_RE.test(trimmed);
}

function countTruthy(items) {
  return items.filter(isPublishedProofSlot).length;
}

function CompactProofSlotsGrid(props) {
  const publishedItems = () => (props.items || []).filter((item) => item.published);
  const pendingItems = () => (props.items || []).filter((item) => !item.published);
  return (
    <>
      <Show when={publishedItems().length > 0}>
        <div class="summary-grid">
          <For each={publishedItems()}>
            {(item) => <MetricCard label={item.label} value={item.value} detail={item.detail} />}
          </For>
        </div>
      </Show>
      <Show when={pendingItems().length > 0}>
        <div class="badge-row" data-testid="gameplay-proof-pending-slots">
          <span class="feedback-detail">
            {tr(
              props.locale,
              `待运行时发布（${pendingItems().length}）：`,
              `Awaiting runtime publication (${pendingItems().length}):`,
            )}
          </span>
          <For each={pendingItems()}>
            {(item) => <Badge class="badge badge--diagnostic">{item.label}</Badge>}
          </For>
        </div>
      </Show>
    </>
  );
}

export function summarizeRendererLabel(rawRenderer, locale) {
  const raw = String(rawRenderer || "").trim();
  if (!raw || raw.toLowerCase() === "n/a" || raw === "-") {
    return tr(locale, "待初始化", "pending");
  }
  if (/swiftshader/i.test(raw)) {
    return "WebGL (SwiftShader)";
  }
  if (/canvas2d/i.test(raw)) {
    return "Canvas 2D";
  }
  const angleMatch = raw.match(/ANGLE\s*\(([^,()]+)(?:,\s*([^,()]+))?/i);
  if (angleMatch) {
    const vendor = angleMatch[1]?.trim();
    const device = angleMatch[2]?.trim();
    return device ? `WebGL (${device})` : `WebGL (${vendor})`;
  }
  return raw.length > 34 ? `${raw.slice(0, 32)}…` : raw;
}

function summarizeControlProfile(rawProfile, locale) {
  const raw = String(rawProfile || "").trim();
  if (!raw || raw === "-") return tr(locale, "默认", "default");
  const isZh = String(locale || "").startsWith("zh");
  if (!isZh) return raw;
  const zhMap = {
    playback: "回放只读",
    interactive: "实时操控",
    live: "实时操控",
    observer: "观察只读",
    director: "导演控制",
    default: "标准操控",
  };
  return zhMap[raw] || raw;
}

function GameplayProofDisclosure(props) {
  const hasPublished = () => Number(props.publishedCount || 0) > 0;
  const statusLabel = () => (
    hasPublished()
      ? tr(
          props.locale,
          `已发布 ${props.publishedCount}/${props.totalSlots} 项`,
          `${props.publishedCount}/${props.totalSlots} published`,
        )
      : tr(
          props.locale,
          `待运行时发布 · ${props.totalSlots} 项槽位`,
          `Pending · ${props.totalSlots} slots`,
        )
  );
  return (
    <details
      class="diagnostic gameplay-proof-disclosure"
      data-testid={props.testId}
      data-proof-published={hasPublished() ? "true" : "false"}
      open={hasPublished()}
    >
      <summary class="gameplay-proof-disclosure__summary">
        <div class="gameplay-proof-disclosure__titles">
          <Show when={props.eyebrow}>
            <span class="gameplay-proof-disclosure__eyebrow">{props.eyebrow}</span>
          </Show>
          <span class="gameplay-proof-disclosure__title">{props.title}</span>
        </div>
        <Badge class={hasPublished() ? "badge badge--accent" : "badge badge--diagnostic"}>
          {statusLabel()}
        </Badge>
      </summary>
      <div class="gameplay-proof-disclosure__body stack">
        <Show when={props.meta}>
          <div class="feedback-detail">{props.meta}</div>
        </Show>
        {props.children}
      </div>
    </details>
  );
}

export function AttractionAndProgressionProofSections(props) {
  const gameplay = () => props.gameplay;
  const locale = () => props.locale;
  const continuation = () => gameplay()?.matureWorldContinuation;
  const proofVal = (raw) => localizeProofFieldForDisplay(raw, locale());

  const attractionSlots = () => {
    const p = gameplay()?.attractionProof;
    return countTruthy([p?.whatICaused, p?.newOption, p?.whyContinue, p?.waitingCost, p?.recovery]);
  };
  const agencySlots = () => {
    const p = gameplay()?.agencyMoves;
    return countTruthy([p?.interrupt, p?.reprioritize, p?.correction, p?.handoff]);
  };
  const progressionSlots = () => {
    const p = gameplay()?.progressionProof;
    return countTruthy([p?.firstWinGoal, p?.playerAction, p?.worldChange, p?.antiGrind]);
  };
  const continuationSlots = () => {
    const p = continuation();
    const base = countTruthy([p?.dependencyStatus, p?.recoveryPath, gameplay()?.shareReplay?.snippet]);
    return base + (Array.isArray(p?.recoveryOptionComparisons) && p.recoveryOptionComparisons.length > 0 ? 1 : 0);
  };

  return (
    <>
      <GameplayProofDisclosure
        testId="gameplay-proof-attraction"
        locale={locale()}
        title={tr(locale(), "吸引力证明", "Attraction Proof")}
        eyebrow={tr(locale(), "首局 0–30 分钟体验", "First 0-30 Min Loop")}
        meta={tr(locale(), "只从权威玩法快照派生首局吸引力证据，未发布槽位折叠汇总。", "Derives first-session attraction evidence from canonical gameplay; unpublished slots collapse.")}
        publishedCount={attractionSlots()}
        totalSlots={5}
      >
        <div class="badge-row">
          <Badge>
            {(() => {
              const v = gameplay()?.attractionProof?.verdict || "unverified";
              return String(locale() || "").startsWith("zh")
                ? ATTRACTION_VERDICT_ZH[v] || v
                : ATTRACTION_VERDICT_EN[v] || String(v).replace(/_/g, " ");
            })()}
          </Badge>
        </div>
        <Show when={gameplay()?.attractionProof?.summary}>
          <div class="feedback-summary">{gameplay().attractionProof.summary}</div>
        </Show>
        <CompactProofSlotsGrid
          locale={locale()}
          items={[
            { label: tr(locale(), "我造成了什么", "What I caused"), value: proofVal(gameplay()?.attractionProof?.whatICaused), published: isPublishedProofSlot(gameplay()?.attractionProof?.whatICaused) },
            { label: tr(locale(), "新选择", "New option"), value: proofVal(gameplay()?.attractionProof?.newOption), published: isPublishedProofSlot(gameplay()?.attractionProof?.newOption) },
            { label: tr(locale(), "为什么继续", "Why continue"), value: proofVal(gameplay()?.attractionProof?.whyContinue), published: isPublishedProofSlot(gameplay()?.attractionProof?.whyContinue) },
            { label: tr(locale(), "等待代价", "Waiting cost"), value: proofVal(gameplay()?.attractionProof?.waitingCost), published: isPublishedProofSlot(gameplay()?.attractionProof?.waitingCost) },
            { label: tr(locale(), "恢复", "Recovery"), value: formatRecoverySummaryForLocale(continuation(), gameplay()?.attractionProof?.recovery, locale()), published: isPublishedProofSlot(gameplay()?.attractionProof?.recovery) },
          ]}
        />
      </GameplayProofDisclosure>

      <GameplayProofDisclosure
        testId="gameplay-proof-agency"
        locale={locale()}
        title={tr(locale(), "玩家能动性动词", "Agency Moves")}
        eyebrow={tr(locale(), "打断 / 重排 / 纠偏", "Interrupt · Reprioritize · Correct")}
        meta={tr(locale(), "仅展示快照已发布的能动性入口。", "Shows only agency entries published by the gameplay snapshot.")}
        publishedCount={agencySlots()}
        totalSlots={4}
      >
        <Show when={gameplay()?.agencyMoves?.summary}>
          <div class="feedback-summary">{gameplay().agencyMoves.summary}</div>
        </Show>
        <CompactProofSlotsGrid
          locale={locale()}
          items={[
            { label: tr(locale(), "打断", "Interrupt"), value: proofVal(gameplay()?.agencyMoves?.interrupt), published: isPublishedProofSlot(gameplay()?.agencyMoves?.interrupt) },
            { label: tr(locale(), "重排", "Reprioritize"), value: proofVal(gameplay()?.agencyMoves?.reprioritize), published: isPublishedProofSlot(gameplay()?.agencyMoves?.reprioritize) },
            { label: tr(locale(), "纠偏", "Correction"), value: proofVal(gameplay()?.agencyMoves?.correction), published: isPublishedProofSlot(gameplay()?.agencyMoves?.correction) },
            { label: tr(locale(), "交接结果", "Handoff"), value: proofVal(gameplay()?.agencyMoves?.handoff), published: isPublishedProofSlot(gameplay()?.agencyMoves?.handoff) },
          ]}
        />
      </GameplayProofDisclosure>

      <GameplayProofDisclosure
        testId="gameplay-proof-first-win"
        locale={locale()}
        title={tr(locale(), "首胜与反刷", "First Win & Anti-Grind")}
        eyebrow={tr(locale(), "首场工业破局", "First Industrial Win")}
        meta={tr(locale(), "对照玩家动作、世界变化与反刷杠杆。", "Pairs player action, world change, and anti-grind leverage.")}
        publishedCount={progressionSlots()}
        totalSlots={4}
      >
        <Show when={gameplay()?.progressionProof?.summary}>
          <div class="feedback-summary">{gameplay().progressionProof.summary}</div>
        </Show>
        <CompactProofSlotsGrid
          locale={locale()}
          items={[
            { label: tr(locale(), "首胜目标", "First Win"), value: proofVal(gameplay()?.progressionProof?.firstWinGoal), published: isPublishedProofSlot(gameplay()?.progressionProof?.firstWinGoal) },
            { label: tr(locale(), "玩家动作", "Player Action"), value: proofVal(gameplay()?.progressionProof?.playerAction), published: isPublishedProofSlot(gameplay()?.progressionProof?.playerAction) },
            { label: tr(locale(), "世界变化", "World Change"), value: proofVal(gameplay()?.progressionProof?.worldChange), published: isPublishedProofSlot(gameplay()?.progressionProof?.worldChange) },
            { label: tr(locale(), "反刷杠杆", "Anti-Grind Leverage"), value: proofVal(gameplay()?.progressionProof?.antiGrind), detail: proofVal(gameplay()?.progressionProof?.leverageVerdict), published: isPublishedProofSlot(gameplay()?.progressionProof?.antiGrind) },
          ]}
        />
      </GameplayProofDisclosure>

      <GameplayProofDisclosure
        testId="gameplay-proof-continuation"
        locale={locale()}
        title={tr(locale(), "成熟世界承接", "Mature-World Continuation")}
        eyebrow={tr(locale(), "修复 / 重建 / 转向", "Repair · Rebuild · Pivot")}
        meta={tr(locale(), "复杂世界下的独立承接与复盘路径。", "Independent continuation and replay paths in a mature world.")}
        publishedCount={continuationSlots()}
        totalSlots={3}
      >
        <Show when={continuation()?.summary}>
          <div class="feedback-summary">{continuation().summary}</div>
        </Show>
        <CompactProofSlotsGrid
          locale={locale()}
          items={[
            { label: tr(locale(), "依赖状态", "Dependency"), value: proofVal(continuation()?.dependencyStatus), published: isPublishedProofSlot(continuation()?.dependencyStatus) },
            { label: tr(locale(), "恢复路径", "Recovery Path"), value: formatRecoverySummaryForLocale(continuation(), continuation()?.recoveryPath, locale()), published: isPublishedProofSlot(continuation()?.recoveryPath) },
            { label: tr(locale(), "分享回放", "Share Replay"), value: proofVal(gameplay()?.shareReplay?.snippet), detail: gameplay()?.shareReplay?.summary, published: isPublishedProofSlot(gameplay()?.shareReplay?.snippet) },
          ]}
        />
        <RecoveryOptionComparisonPanel continuation={continuation()} locale={locale()} tr={tr} />
      </GameplayProofDisclosure>
    </>
  );
}

export function CapabilityEconomicsDisclosureSection(props) {
  const gameplay = () => props.gameplay;
  const locale = () => props.locale;
  const publishedSlots = () => {
    const econ = gameplay()?.economicSurface;
    return countTruthy([econ?.input, econ?.output, econ?.unlockedValue, econ?.repairAction, econ?.nextValue]);
  };
  return (
    <GameplayProofDisclosure
      testId="gameplay-proof-economics"
      locale={locale()}
      title={tr(locale(), "能力经济可读性", "Capability Economics")}
      eyebrow={tr(locale(), "下一步会带来什么", "What The Next Move Changes")}
      meta={tr(locale(), "拆分投入、产出、新用途与下一步指引。", "Summarizes input, output, unlocked use, and next action guidance.")}
      publishedCount={publishedSlots()}
      totalSlots={5}
    >
      <CompactProofSlotsGrid
        locale={locale()}
        items={[
          { label: tr(locale(), "投入", "Input"), value: gameplay()?.economicSurface?.input, published: isPublishedProofSlot(gameplay()?.economicSurface?.input) },
          { label: tr(locale(), "产出", "Output"), value: gameplay()?.economicSurface?.output, published: isPublishedProofSlot(gameplay()?.economicSurface?.output) },
          { label: tr(locale(), "新用途", "New Use"), value: gameplay()?.economicSurface?.unlockedValue, published: isPublishedProofSlot(gameplay()?.economicSurface?.unlockedValue) },
          {
            label: tr(locale(), "下一步操作指引", "Next Action Guidance"),
            value: gameplay()?.economicSurface?.repairAction,
            detail: gameplay()?.economicSurface?.blockerLabel
              ? tr(locale(), `当前阻塞归类: ${gameplay().economicSurface.blockerLabel}`, `Current blocker class: ${gameplay().economicSurface.blockerLabel}`)
              : null,
            published: isPublishedProofSlot(gameplay()?.economicSurface?.repairAction),
          },
          { label: tr(locale(), "下一步价值", "Next Value"), value: gameplay()?.economicSurface?.nextValue, published: isPublishedProofSlot(gameplay()?.economicSurface?.nextValue) },
        ]}
      />
    </GameplayProofDisclosure>
  );
}

export function RuntimeTransportAndExecutionLanes(props) {
  const locale = () => props.locale();
  const isZh = () => String(locale() || "").startsWith("zh");
  const state = props.state;
  const debugContext = () => props.selectedDebugContext();
  const wsUrl = () => (state.wsUrl && state.wsUrl !== "-" ? state.wsUrl : null);

  return (
    <>
      <div class="badge-row">
        <Show when={wsUrl()} fallback={<Badge class="badge badge--diagnostic">{tr(locale(), "连接：离线快照", "Connection: offline snapshot")}</Badge>}>
          {(url) => <Badge>{isZh() ? `连接：${url()}` : `Connection: ${url()}`}</Badge>}
        </Show>
        <Badge>{isZh() ? `渲染：${summarizeRendererLabel(state.renderer, locale())}` : `Renderer: ${summarizeRendererLabel(state.renderer, locale())}`}</Badge>
        <Badge>{isZh() ? `控制模式：${summarizeControlProfile(state.controlProfile, locale())}` : `Profile: ${summarizeControlProfile(state.controlProfile, locale())}`}</Badge>
      </div>
      <Show when={state.renderer || state.viewerReason}>
        <details class="diagnostic diagnostics-telemetry-disclosure" data-testid="diagnostics-transport-raw">
          <summary>{tr(locale(), "查看环境与渲染器原始参数", "View raw transport & renderer strings")}</summary>
          <div class="badge-row diagnostics-telemetry-disclosure__badges">
            <Badge class="badge badge--diagnostic">{`ws=${state.wsUrl || "-"}`}</Badge>
            <Badge class="badge badge--diagnostic">{`entryReason=${state.viewerReason || "-"}`}</Badge>
            <Badge class="badge badge--diagnostic">{`renderer=${state.renderer || "n/a"}`}</Badge>
            <Badge class="badge badge--diagnostic">{`controlProfile=${state.controlProfile || "-"}`}</Badge>
          </div>
        </details>
      </Show>

      <details
        class="diagnostic diagnostics-telemetry-disclosure"
        data-testid="diagnostics-execution-lanes-disclosure"
        open={Boolean(debugContext()?.provider_check_error || debugContext()?.fallback_reason || debugContext()?.provider_check_fallback_reason) ? true : undefined}
      >
        <summary>
          <span>{tr(locale(), "执行通道", "Execution Lanes")}</span>
          <Badge class="badge badge--diagnostic">
            {debugContext()
              ? (isZh() ? `${debugContext().provider_mode || "默认通道"}` : `${debugContext().provider_mode || "default"}`)
              : tr(locale(), "按需核查", "on demand")}
          </Badge>
        </summary>
        <div class="stack flow-top">
        <Show
          when={debugContext()}
          fallback={
            <EmptyState>
              {state.selectedKind === "agent" && state.selectedId
                ? tr(
                    locale(),
                    "当前行动体未上报独立执行通道探测元数据。",
                    "No execution-lane probe metadata published for the selected agent.",
                  )
                : tr(
                    locale(),
                    "先选中一个行动体，才能查看当前执行通道元数据。",
                    "Select an agent to inspect the current execution-lane metadata.",
                  )}
            </EmptyState>
          }
        >
          {(debug) => {
            const hasFallback = () => Boolean(debug().fallback_reason || debug().provider_check_fallback_reason);
            return (
              <>
                <div class="badge-row">
                  <Badge class="badge badge--accent">{tr(locale(), "当前行动体通道", "selected agent lane")}</Badge>
                  <Badge>{isZh() ? `提供方：${debug().provider_mode || "未上报"}` : `Provider: ${debug().provider_mode || "unreported"}`}</Badge>
                  <Badge>{isZh() ? `模式：${debug().execution_mode || "未上报"}` : `Mode: ${debug().execution_mode || "unreported"}`}</Badge>
                  <Show when={debug().environment_class}>
                    <Badge>{isZh() ? `环境：${debug().environment_class}` : `Environment: ${debug().environment_class}`}</Badge>
                  </Show>
                  <Show when={debug().agent_profile}>
                    <Badge>{isZh() ? `配置：${debug().agent_profile}` : `Profile: ${debug().agent_profile}`}</Badge>
                  </Show>
                </div>
                <div class="badge-row">
                  <Badge class="badge badge--accent">{tr(locale(), "提供方探测", "provider check")}</Badge>
                  <Badge class={debug().provider_check_status === "healthy" ? "badge badge--good" : "badge"}>
                    {isZh() ? `状态：${debug().provider_check_status || "待探测"}` : `Status: ${debug().provider_check_status || "pending"}`}
                  </Badge>
                  <Show when={debug().provider_check_source}>
                    <Badge>{isZh() ? `来源：${debug().provider_check_source}` : `Source: ${debug().provider_check_source}`}</Badge>
                  </Show>
                  <Badge class={hasFallback() ? "badge badge--warn" : "badge badge--good"}>
                    {hasFallback()
                      ? (isZh()
                          ? `回退：${debug().fallback_reason || debug().provider_check_fallback_reason}`
                          : `Fallback: ${debug().fallback_reason || debug().provider_check_fallback_reason}`)
                      : tr(locale(), "无降级回退", "no fallback")}
                  </Badge>
                </div>
                <Show
                  when={
                    debug().provider_check_error
                    || debug().provider_reported_capabilities?.length
                    || debug().provider_reported_supported_action_sets?.length
                  }
                >
                  <div class="badge-row">
                    <Show when={debug().provider_reported_capabilities?.length}>
                      <Badge>{isZh() ? `实际能力：${debug().provider_reported_capabilities.join(", ")}` : `Capabilities: ${debug().provider_reported_capabilities.join(", ")}`}</Badge>
                    </Show>
                    <Show when={debug().provider_reported_supported_action_sets?.length}>
                      <Badge>{isZh() ? `支持动作集：${debug().provider_reported_supported_action_sets.join(", ")}` : `Action sets: ${debug().provider_reported_supported_action_sets.join(", ")}`}</Badge>
                    </Show>
                    <Show when={debug().provider_check_error}>
                      <Badge class="badge badge--warn">{isZh() ? `探测异常：${debug().provider_check_error}` : `Probe error: ${debug().provider_check_error}`}</Badge>
                    </Show>
                  </div>
                </Show>
                <details class="diagnostic recent-event__payload-disclosure" data-testid="execution-lane-raw-disclosure">
                  <summary>{tr(locale(), "查看执行通道契约与探测原始 JSON", "View raw execution lane & probe JSON")}</summary>
                  <EmptyState class="flow-lift--tight">
                    {tr(
                      locale(),
                      "包含观测/动作 Schema 版本及 runtime_live 对 /v1/provider/info 与 /v1/provider/health 的完整探测字段。",
                      "Includes observation/action schema versions and full runtime_live /v1/provider/info & /v1/provider/health probe fields.",
                    )}
                  </EmptyState>
                  <JsonBlock value={debug()} />
                </details>
              </>
            );
          }}
        </Show>
        </div>
      </details>
    </>
  );
}
