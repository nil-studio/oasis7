import { Show } from "solid-js";
import { tr } from "./viewer_i18n.js";
import { localizeGameplayProseText } from "./viewer_gameplay_snapshot_i18n.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { JsonBlock, MetricCard, PanelSection } from "./viewer_ui_cards.jsx";
import { RecoveryOptionComparisonPanel, formatRecoverySummaryForLocale } from "./recovery_option_comparison_panel.jsx";

const PLACEHOLDER_SLOT_RE = /^(等待|待发布|待提交|待回执|待验证|未验证|恢复可行性未知|尚未|暂无|waiting\b|unverified\b|not published\b|not submitted\b|recovery feasibility unknown\b|unavailable\b|n\/a\b|-+$)/i;

const ATTRACTION_VERDICT_ZH = {
  unverified: "待验证",
  verified: "已验证",
  progression_pass_but_attraction_weak: "推进达标 · 首局反馈偏弱",
  attraction_evidence_present: "首局吸引力证据齐备",
  attraction_watch: "吸引力持续观察",
  agency_weakened: "玩家能动性受阻",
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

export function localizeProofFieldForDisplay(value, locale) {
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

export function GameplayProofDisclosure(props) {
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
        meta={tr(locale(), "只从权威玩法快照派生首局吸引力证据；缺失项会显示为等待或未验证。", "Derives first-session attraction evidence only from canonical player_gameplay; missing signals stay waiting or unverified.")}
        publishedCount={attractionSlots()}
        totalSlots={5}
      >
        <div class="badge-row">
          <Badge>
            {(() => {
              const v = gameplay()?.attractionProof?.verdict || "unverified";
              return String(locale() || "").startsWith("zh") ? ATTRACTION_VERDICT_ZH[v] || v : v;
            })()}
          </Badge>
        </div>
        <div class="feedback-summary">
          {gameplay()?.attractionProof?.summary || tr(locale(), "等待吸引力证据发布。", "Waiting for attraction proof.")}
        </div>
        <div class="summary-grid">
          <MetricCard label={tr(locale(), "我造成了什么", "What I caused")} value={proofVal(gameplay()?.attractionProof?.whatICaused) || tr(locale(), "等待玩家导致的世界变化", "waiting for player-caused world change")} />
          <MetricCard label={tr(locale(), "新选择", "New option")} value={proofVal(gameplay()?.attractionProof?.newOption) || tr(locale(), "等待新选择", "waiting for new option")} />
          <MetricCard label={tr(locale(), "为什么继续", "Why continue")} value={proofVal(gameplay()?.attractionProof?.whyContinue) || tr(locale(), "等待下一分支", "waiting for next branch")} />
          <MetricCard label={tr(locale(), "等待代价", "Waiting cost")} value={proofVal(gameplay()?.attractionProof?.waitingCost) || tr(locale(), "等待 / 未验证", "waiting/unverified")} />
          <MetricCard label={tr(locale(), "恢复", "Recovery")} value={formatRecoverySummaryForLocale(continuation(), gameplay()?.attractionProof?.recovery, locale()) || tr(locale(), "等待恢复路径", "waiting for recovery path")} />
        </div>
      </GameplayProofDisclosure>

      <GameplayProofDisclosure
        testId="gameplay-proof-agency"
        locale={locale()}
        title={tr(locale(), "玩家能动性动词", "Agency Moves")}
        eyebrow={tr(locale(), "核心能动性 · 打断 / 重排 / 纠偏", "Interrupt · Reprioritize · Correct")}
        meta={tr(locale(), "只展示已由玩法快照发布或可从现有状态推导的能动性入口，不在观察器里伪造新动作。", "Shows only agency entries published by the gameplay snapshot or derived from current state; the viewer does not invent new actions.")}
        publishedCount={agencySlots()}
        totalSlots={4}
      >
        <div class="feedback-summary">
          {gameplay()?.agencyMoves?.summary || tr(locale(), "等待玩家能动性动词发布。", "Waiting for player agency moves.")}
        </div>
        <div class="summary-grid">
          <MetricCard label={tr(locale(), "打断", "Interrupt")} value={proofVal(gameplay()?.agencyMoves?.interrupt) || tr(locale(), "未验证", "unverified")} />
          <MetricCard label={tr(locale(), "重排", "Reprioritize")} value={proofVal(gameplay()?.agencyMoves?.reprioritize) || tr(locale(), "未验证", "unverified")} />
          <MetricCard label={tr(locale(), "纠偏", "Correction")} value={proofVal(gameplay()?.agencyMoves?.correction) || tr(locale(), "等待替代意图", "waiting for replacement intent")} />
          <MetricCard label={tr(locale(), "交接结果", "Handoff")} value={proofVal(gameplay()?.agencyMoves?.handoff) || tr(locale(), "等待新旧意图交接", "waiting for handoff")} />
        </div>
      </GameplayProofDisclosure>

      <GameplayProofDisclosure
        testId="gameplay-proof-first-win"
        locale={locale()}
        title={tr(locale(), "首胜与反刷", "First Win & Anti-Grind")}
        eyebrow={tr(locale(), "首场工业破局与杠杆验证", "Small-Player First Industrial Win")}
        meta={tr(locale(), "把玩家动作、世界变化和杠杆类型放在一起，避免首胜只变成产量数字。", "Pairs player action, world change, and leverage class so the first win is not reduced to output volume.")}
        publishedCount={progressionSlots()}
        totalSlots={4}
      >
        <div class="feedback-summary">
          {gameplay()?.progressionProof?.summary || tr(locale(), "等待首胜与反刷证据发布。", "Waiting for first-win and anti-grind evidence.")}
        </div>
        <div class="summary-grid">
          <MetricCard label={tr(locale(), "首胜目标", "First Win")} value={proofVal(gameplay()?.progressionProof?.firstWinGoal) || tr(locale(), "待发布", "not published")} />
          <MetricCard label={tr(locale(), "玩家动作", "Player Action")} value={proofVal(gameplay()?.progressionProof?.playerAction) || tr(locale(), "待提交", "not submitted")} />
          <MetricCard label={tr(locale(), "世界变化", "World Change")} value={proofVal(gameplay()?.progressionProof?.worldChange) || tr(locale(), "待回执", "waiting for receipt")} />
          <MetricCard label={tr(locale(), "反刷杠杆", "Anti-Grind Leverage")} value={proofVal(gameplay()?.progressionProof?.antiGrind) || tr(locale(), "待验证", "unverified")} detail={proofVal(gameplay()?.progressionProof?.leverageVerdict)} />
        </div>
      </GameplayProofDisclosure>

      <GameplayProofDisclosure
        testId="gameplay-proof-continuation"
        locale={locale()}
        title={tr(locale(), "成熟世界承接", "Mature-World Continuation")}
        eyebrow={tr(locale(), "修复 / 重建 / 转向", "Repair · Rebuild · Pivot")}
        meta={tr(locale(), "呈现世界变复杂之后，小玩家是否仍有独立承接路径和可复盘短故事。", "Shows whether small players retain independent continuation paths and replayable story evidence after the world becomes complex.")}
        publishedCount={continuationSlots()}
        totalSlots={3}
      >
        <div class="feedback-summary">
          {continuation()?.summary || tr(locale(), "等待成熟世界承接证据发布。", "Waiting for mature-world continuation evidence.")}
        </div>
        <div class="summary-grid">
          <MetricCard label={tr(locale(), "依赖状态", "Dependency")} value={(() => { const d = continuation()?.dependencyStatus; return !d || d === "unverified" ? tr(locale(), "待验证", "unverified") : proofVal(d); })()} />
          <MetricCard label={tr(locale(), "恢复路径", "Recovery Path")} value={formatRecoverySummaryForLocale(continuation(), continuation()?.recoveryPath, locale()) || tr(locale(), "等待运行时指引", "waiting for runtime guidance")} />
          <MetricCard label={tr(locale(), "分享回放", "Share Replay")} value={proofVal(gameplay()?.shareReplay?.snippet) || tr(locale(), "等待可复盘片段", "waiting for replayable snippet")} detail={gameplay()?.shareReplay?.summary} />
        </div>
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
      meta={tr(locale(), "把当前玩法拆成投入、产出、新用途、操作指引和下一步效果，帮助玩家判断现在该补资源、推进一步，还是换目标。", "Break the current loop into input, output, new use, action guidance, and next effect so the player can choose whether to refill resources, advance one step, or switch targets.")}
      publishedCount={publishedSlots()}
      totalSlots={5}
    >
      <div class="summary-grid">
        <MetricCard label={tr(locale(), "投入", "Input")} value={gameplay()?.economicSurface?.input || tr(locale(), "待发布", "not published")} />
        <MetricCard label={tr(locale(), "产出", "Output")} value={gameplay()?.economicSurface?.output || tr(locale(), "待发布", "not published")} />
        <MetricCard label={tr(locale(), "新用途", "New Use")} value={gameplay()?.economicSurface?.unlockedValue || tr(locale(), "待发布", "not published")} />
        <MetricCard
          label={tr(locale(), "下一步操作指引", "Next Action Guidance")}
          value={gameplay()?.economicSurface?.repairAction || tr(locale(), "待发布", "not published")}
          detail={
            gameplay()?.economicSurface?.blockerLabel
              ? tr(locale(), `当前阻塞归类: ${gameplay().economicSurface.blockerLabel}`, `Current blocker class: ${gameplay().economicSurface.blockerLabel}`)
              : null
          }
        />
        <MetricCard label={tr(locale(), "下一步价值", "Next Value")} value={gameplay()?.economicSurface?.nextValue || tr(locale(), "待发布", "not published")} />
      </div>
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
        <Show when={wsUrl()} fallback={<Badge class="badge badge--diagnostic">{tr(locale(), "连接：离线快照", "ws=offline")}</Badge>}>
          {(url) => <Badge>{isZh() ? `连接：${url()}` : `ws=${url()}`}</Badge>}
        </Show>
        <Badge>{isZh() ? `渲染：${summarizeRendererLabel(state.renderer, locale())}` : `renderer=${summarizeRendererLabel(state.renderer, locale())}`}</Badge>
        <Badge>{isZh() ? `控制模式：${summarizeControlProfile(state.controlProfile, locale())}` : `profile=${summarizeControlProfile(state.controlProfile, locale())}`}</Badge>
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
                  <Badge>{isZh() ? `提供方：${debug().provider_mode || "未上报"}` : `provider=${debug().provider_mode || "-"}`}</Badge>
                  <Badge>{isZh() ? `模式：${debug().execution_mode || "未上报"}` : `mode=${debug().execution_mode || "-"}`}</Badge>
                  <Show when={debug().environment_class}>
                    <Badge>{isZh() ? `环境：${debug().environment_class}` : `env=${debug().environment_class}`}</Badge>
                  </Show>
                  <Show when={debug().agent_profile}>
                    <Badge>{isZh() ? `配置：${debug().agent_profile}` : `profile=${debug().agent_profile}`}</Badge>
                  </Show>
                </div>
                <div class="badge-row">
                  <Badge class="badge badge--accent">{tr(locale(), "提供方探测", "provider check")}</Badge>
                  <Badge class={debug().provider_check_status === "healthy" ? "badge badge--good" : "badge"}>
                    {isZh() ? `状态：${debug().provider_check_status || "待探测"}` : `status=${debug().provider_check_status || "-"}`}
                  </Badge>
                  <Show when={debug().provider_check_source}>
                    <Badge>{isZh() ? `来源：${debug().provider_check_source}` : `source=${debug().provider_check_source}`}</Badge>
                  </Show>
                  <Badge class={hasFallback() ? "badge badge--warn" : "badge badge--good"}>
                    {hasFallback()
                      ? (isZh()
                          ? `回退：${debug().fallback_reason || debug().provider_check_fallback_reason}`
                          : `fallback=${debug().fallback_reason || debug().provider_check_fallback_reason}`)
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
                      <Badge>{isZh() ? `实际能力：${debug().provider_reported_capabilities.join(", ")}` : `actualCaps=${debug().provider_reported_capabilities.join(",")}`}</Badge>
                    </Show>
                    <Show when={debug().provider_reported_supported_action_sets?.length}>
                      <Badge>{isZh() ? `支持动作集：${debug().provider_reported_supported_action_sets.join(", ")}` : `actualActions=${debug().provider_reported_supported_action_sets.join(",")}`}</Badge>
                    </Show>
                    <Show when={debug().provider_check_error}>
                      <Badge class="badge badge--warn">{isZh() ? `探测异常：${debug().provider_check_error}` : `checkError=${debug().provider_check_error}`}</Badge>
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
