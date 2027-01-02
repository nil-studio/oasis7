import { For, Show } from "solid-js";

const RECOVERY_OPTION_LABELS = {
  kind: {
    repair: ["修复", "Repair"],
    rebuild: ["重建", "Rebuild"],
    pivot: ["转向", "Pivot"],
  },
  time: {
    short: ["短期", "Short"],
    medium: ["中期", "Medium"],
  },
  resource: {
    focused_local_input: ["集中本地投入", "Focused local input"],
    broader_local_reinvestment: ["更广泛的本地再投入", "Broader local reinvestment"],
    redirected_local_commitment: ["转向本地投入", "Redirected local commitment"],
  },
  risk: {
    low: ["低", "Low"],
    moderate: ["中等", "Moderate"],
    tradeoff: ["权衡", "Trade-off"],
  },
};

function humanizeRecoveryOptionValue(value) {
  const words = String(value || "").trim().replace(/[_-]+/g, " ").replace(/\s+/g, " ");
  if (!words) return "—";
  return words.replace(/\b\w/g, (letter) => letter.toUpperCase());
}

export function recoveryOptionDisplayLabel(category, value, locale, tr) {
  const labels = RECOVERY_OPTION_LABELS[category]?.[value];
  if (labels) return tr(locale, labels[0], labels[1]);
  const humanized = humanizeRecoveryOptionValue(value);
  return tr(locale, `未知：${humanized}`, humanized);
}

function RecoveryMetric(props) {
  return (
    <div class="metric">
      <div class="metric__label">{props.label}</div>
      <div class="metric__value">{props.value}</div>
    </div>
  );
}

const RECOVERY_ASSESSMENT_KIND_ZH = {
  repair: "修复",
  rebuild: "重建",
  pivot: "转向",
  current_recipe_run: "执行当前配方",
};

const RECOVERY_ASSESSMENT_STATUS_ZH = {
  available: "可用",
  blocked: "受阻",
  unknown: "待确认",
  unavailable: "不可用",
};

const RECOVERY_ASSESSMENT_REASON_ZH = {
  unsupported_recovery_action: "暂不支持该恢复动作。",
  spectator_has_no_personal_capability: "请先选中归属你的 Agent 以核查个人恢复能力。",
  personal_owner_unavailable: "当前无法解析个人归属身份。",
  current_line_evidence_unavailable: "缺少当前产线权威证据。",
  current_execution_authority_unavailable: "当前执行权限暂无法验证。",
  canonical_recipe_quote_unavailable: "当前配方报价暂不可用。",
  canonical_recipe_admission_rejected: "当前规则或资源条件阻碍该配方排产。",
  canonical_recipe_quote_available: "当前报价支持本次排产；提交时将重新复核。",
};

const LEGACY_RECOVERY_SEGMENT_ZH_RE = /^(Repair|Rebuild|Pivot|Run the current recipe|Recovery):\s*([A-Za-z_]+)\s*·\s*(.+)$/;
const LEGACY_RECOVERY_KIND_MAP_ZH = {
  Repair: "修复",
  Rebuild: "重建",
  Pivot: "转向",
  "Run the current recipe": "执行当前配方",
  Recovery: "恢复",
};
const LEGACY_RECOVERY_REASON_TEXT_ZH = {
  "This recovery action is not supported.": "暂不支持该恢复动作。",
  "Select an owned Agent to inspect personal capability.": "请先选中归属你的 Agent 以核查个人恢复能力。",
  "The current owner could not be resolved.": "当前无法解析个人归属身份。",
  "Current line evidence is unavailable.": "缺少当前产线权威证据。",
  "Current execution authority could not be verified.": "当前执行权限暂无法验证。",
  "A current recipe quote is unavailable.": "当前配方报价暂不可用。",
  "Current rules or resources block this recipe run.": "当前规则或资源条件阻碍该配方排产。",
  "A current quote supports this run; submission will recheck it.": "当前报价支持本次排产；提交时将重新复核。",
  "Current evidence is unavailable.": "缺少当前权威证据。",
};

export function formatRecoverySummaryForLocale(continuation, fallbackText, locale) {
  const isZh = String(locale || "").toLowerCase().startsWith("zh");
  if (!isZh) return fallbackText;
  const assessments = continuation?.recoveryAssessments;
  if (Array.isArray(assessments) && assessments.length > 0) {
    return assessments.map((item) => {
      const kind = RECOVERY_ASSESSMENT_KIND_ZH[item?.kind] || "恢复";
      const rawStatus = String(item?.status || "unknown").trim();
      const status = RECOVERY_ASSESSMENT_STATUS_ZH[rawStatus.toLowerCase()] || `未知：${humanizeRecoveryOptionValue(rawStatus)}`;
      const reason = RECOVERY_ASSESSMENT_REASON_ZH[item?.reasonCode] || "缺少当前权威证据。";
      return `${kind}：${status} · ${reason}`;
    }).join(" / ");
  }
  if (typeof fallbackText === "string" && fallbackText.includes(" · ")) {
    const segments = fallbackText.split(" / ");
    let changed = false;
    const localizedSegments = segments.map((seg) => {
      const match = seg.trim().match(LEGACY_RECOVERY_SEGMENT_ZH_RE);
      if (!match) return seg;
      changed = true;
      const kind = LEGACY_RECOVERY_KIND_MAP_ZH[match[1]] || "恢复";
      const status = RECOVERY_ASSESSMENT_STATUS_ZH[match[2].toLowerCase()] || `未知：${humanizeRecoveryOptionValue(match[2])}`;
      const reason = LEGACY_RECOVERY_REASON_TEXT_ZH[match[3].trim()] || match[3].trim();
      return `${kind}：${status} · ${reason}`;
    });
    if (changed) return localizedSegments.join(" / ");
  }
  return fallbackText;
}

export function RecoveryOptionComparisonPanel(props) {
  const continuation = () => props.continuation || {};
  const options = () => continuation().recoveryOptionComparisons || [];
  const text = (zh, en) => props.tr(props.locale, zh, en);

  return (
    <Show
      when={options().length > 0}
      fallback={
        <RecoveryMetric
          label={text("恢复选项", "Recovery Options")}
          value={formatRecoverySummaryForLocale(continuation(), continuation().recoveryOptions, props.locale) || text("待发布", "not published")}
        />
      }
    >
      <div class="event-list" role="list" aria-label={text("恢复选项", "Recovery Options")} data-testid="viewer-recovery-options">
        <For each={options()}>
          {(option) => (
            <div class="event-card recovery-option-card" role="listitem">
              <div class="event-card__title"><span>{recoveryOptionDisplayLabel("kind", option.kind, props.locale, props.tr)}</span></div>
              <div data-testid="viewer-recovery-option" data-recovery-kind={option.kind}>
                <div class="summary-grid">
                  <RecoveryMetric label={text("时间", "Time")} value={recoveryOptionDisplayLabel("time", option.timeClass, props.locale, props.tr)} />
                  <RecoveryMetric label={text("资源", "Resources")} value={recoveryOptionDisplayLabel("resource", option.resourceClass, props.locale, props.tr)} />
                  <RecoveryMetric label={text("风险", "Risk")} value={recoveryOptionDisplayLabel("risk", option.riskClass, props.locale, props.tr)} />
                  <RecoveryMetric label={text("保留收益", "Retains")} value={option.retainedBenefit} />
                  <RecoveryMetric label={text("推荐原因", "Why")} value={option.recommendationReason} />
                </div>
              </div>
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}
