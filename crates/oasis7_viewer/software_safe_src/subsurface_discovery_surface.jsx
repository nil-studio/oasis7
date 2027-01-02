import { InlineHelpTip } from "./viewer_ui_cards.jsx";
import { getPhase4MidgameHelpUnit } from "./viewer_phase4_playability_escort.js";
import { For, Show, createEffect, createMemo } from "solid-js";
import { KEYED_ACTION_STATES, createKeyedActionStore } from "./domain_models/keyed_action_store.js";
import {
  dispatchSubsurfaceSurvey,
  resolveSubsurfaceDiscoverySummary,
} from "./outcome_dispatch_model.js";
import { pixelWorldReadableLocationLabel } from "./pixel_world_identity.js";
import { syncSubsurfaceStrataOverlay } from "./pixel_world_subsurface_strata.js";
import {
  formatChineseMaterialLabel,
  humanizeStackSummaryForUi,
} from "./pixel_world_bilingual_labels.js";

function humanizeChineseStackSummary(summary) {
  const str = String(summary || "").trim();
  if (!str) return "";
  return str
    .replace(/\b([a-z][a-z0-9_]+)\s*:\s*(\d+)/gi, (_, slug, qty) => `${formatChineseMaterialLabel(slug)} ×${qty}`)
    .replace(/\b([a-z][a-z0-9]*(?:_[a-z0-9]+)+)(?=\s*(?:[+-]?\d|[×x]\s*\d))/gi, (slug) => formatChineseMaterialLabel(slug));
}

function resolveSiteLabel(locationsMap, siteId, isZh) {
  if (!siteId) return "";
  const raw = locationsMap && typeof locationsMap === "object"
    ? (Array.isArray(locationsMap)
      ? locationsMap.find((l) => l?.id === siteId)
      : locationsMap[siteId])
    : null;
  return pixelWorldReadableLocationLabel(raw, siteId, isZh);
}

function resolveDefaultTargetFactoryId(model, siteId) {
  const modules = model?.module_visual_entities && typeof model.module_visual_entities === "object"
    ? Object.entries(model.module_visual_entities)
    : [];
  for (const [key, mod] of modules) {
    const locId = mod?.location_id || mod?.anchor?.data?.location_id;
    if (locId && locId === siteId) {
      return String(mod?.entity_id || key);
    }
  }
  for (const [key, mod] of modules) {
    const fk = String(mod?.factory_kind || mod?.module_id || "").toLowerCase();
    if (fk.includes("miner") || fk.includes("smelter") || fk.includes("factory")) {
      return String(mod?.entity_id || key);
    }
  }
  return modules[0] ? String(modules[0][1]?.entity_id || modules[0][0]) : `miner:${siteId}`;
}

export function SubsurfaceDiscoverySurface(props) {
  const localeStr = () => (typeof props.locale === "function" ? props.locale() : props.locale || "en");
  const zh = () => String(localeStr()).toLowerCase().startsWith("zh");
  const surveyStore = createKeyedActionStore();

  const snapshot = () => props.core?.state?.snapshot || {};
  const gp = () => snapshot()?.player_gameplay;
  const locationsMap = () => snapshot()?.model?.locations || {};
  const summary = createMemo(() => resolveSubsurfaceDiscoverySummary(gp(), localeStr()));

  createEffect(() => {
    const s = summary();
    syncSubsurfaceStrataOverlay({
      reveals: s.items,
      maskedSiteIds: s.maskedSiteIds,
    });
  });

  const sensorUnits = createMemo(() => {
    const raw = props.sensorPackRemainingUnits ?? gp()?.sensor_pack_remaining_service_units;
    if (typeof raw !== "number" || !Number.isFinite(raw) || raw < 0 || raw >= 0xffffffff) {
      return null;
    }
    return Math.floor(raw);
  });
  const charter = createMemo(() => {
    const raw = props.regionalCharter ?? gp()?.regional_charter;
    if (!raw || typeof raw !== "object") return null;
    const material = String(raw.material_kind || raw.demanded_material || "").trim();
    const target = Number(raw.target_qty);
    if (!material || !Number.isFinite(target) || target <= 0) return null;
    const delivered = Number(raw.delivered_qty ?? raw.matched_qty ?? 0);
    return {
      charterId: String(raw.charter_id || ""),
      material,
      delivered: Number.isFinite(delivered) ? Math.max(0, Math.floor(delivered)) : 0,
      target: Math.floor(target),
      expiresAtTick: raw.expires_at_tick ?? null,
    };
  });
  const hasContent = () => summary().revealedCount > 0
    || summary().maskedSiteIds.length > 0
    || sensorUnits() !== null
    || charter() !== null;

  const handleLocateSite = (siteId) => {
    if (!siteId) return;
    if (typeof props.onLocateSite === "function") {
      props.onLocateSite(siteId);
    } else if (typeof props.core?.selectEntity === "function") {
      props.core.selectEntity("location", siteId);
    }
    const loc = locationsMap()?.[siteId];
    if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
      window.dispatchEvent(new CustomEvent("oasis7:pixel-world-pan-to-entity", {
        detail: { kind: "location", id: siteId, pos: loc?.pos || null },
      }));
    }
  };

  const resolveActiveAgentId = () => {
    const coreState = props.core?.state;
    const selectedAgentId = coreState?.selectedKind === "agent" ? coreState?.selectedId : "";
    return String(
      props.agentId
      || selectedAgentId
      || Object.keys(snapshot()?.model?.agents || {})[0]
      || "agent-0",
    ).trim();
  };
  const surveyKey = (agentId, siteId) => `${agentId}::${siteId}`;

  let lastWorldId;
  createEffect(() => {
    const worldId = String(props.core?.state?.worldId ?? snapshot()?.world_id ?? "");
    if (lastWorldId !== undefined && worldId !== lastWorldId) {
      surveyStore.resetScope();
    }
    lastWorldId = worldId;
  });

  const handleDispatchSurvey = async (siteId) => {
    if (!siteId) return;
    const activeAgentId = resolveActiveAgentId();
    const key = surveyKey(activeAgentId, siteId);
    if (surveyStore.isBusy(key) || surveyStore.getStatus(key) === KEYED_ACTION_STATES.DISPATCHED) {
      return;
    }
    const targetFactoryId = resolveDefaultTargetFactoryId(snapshot()?.model, siteId);
    await surveyStore.run(
      key,
      () => dispatchSubsurfaceSurvey(props.core, activeAgentId, siteId, targetFactoryId, { awaitAck: true }),
      {
        allowReplayWhenDispatched: false,
        initialData: { factoryId: targetFactoryId },
        terminalSuccessState: KEYED_ACTION_STATES.DISPATCHED,
        classifyResult: (res) => (res && res.ok === false
          ? { ok: false, status: KEYED_ACTION_STATES.FAILED, message: String(res.reason || "survey_rejected") }
          : { ok: true }),
        formatThrownError: (err) => String(err?.message || err || "survey_failed"),
      },
    );
  };

  return (
    <Show when={hasContent()}>
      <section
        class="card subsurface-discovery-card"
        data-subsurface-discovery-surface
        data-revealed-count={String(summary().revealedCount)}
        data-masked-count={String(summary().maskedSiteIds.length)}
      >
        <div class="badge-row">
          <span class="badge badge--accent">
            {zh() ? "⬡ 深层地质与富矿揭晓" : "⬡ Subsurface Strata & Reveals"}
          </span>
          {(() => { const h = getPhase4MidgameHelpUnit("H08", localeStr()); return <InlineHelpTip id={h.id} locale={localeStr()} label={h.label} title={h.title} lines={h.lines} />; })()}
          <Show when={summary().revealedCount > 0}>
            <span class="badge badge--good" data-subsurface-revealed-count>
              {zh() ? `已揭晓 ${summary().revealedCount}` : `Revealed ${summary().revealedCount}`}
            </span>
          </Show>
          <Show when={summary().maskedSiteIds.length > 0}>
            <span class="badge" data-subsurface-masked-count>
              {zh() ? `待勘探 ${summary().maskedSiteIds.length}` : `Unsurveyed ${summary().maskedSiteIds.length}`}
            </span>
          </Show>
          <Show when={sensorUnits() !== null}>
            <span class="badge" data-subsurface-sensor-durability={String(sensorUnits())}>
              {zh() ? `勘探包耐久 ${sensorUnits()}` : `SensorPack ${sensorUnits()} uses`}
            </span>
          </Show>
          <Show when={charter()}>
            {(c) => (
              <span class="badge badge--accent" data-regional-charter-chip={c().charterId || c().material}>
                {`${zh() ? formatChineseMaterialLabel(c().material) : c().material} ${c().delivered}/${c().target}`}
                {c().expiresAtTick !== null ? ` · ≤t${c().expiresAtTick}` : ""}
                <Show when={typeof props.onFulfillCharter === "function"}>
                  <button
                    type="button"
                    class="subsurface-action-btn"
                    data-regional-charter-fulfill-btn
                    onClick={() => props.onFulfillCharter(c())}
                  >
                    {zh() ? "履约" : "Fulfill"}
                  </button>
                </Show>
              </span>
            )}
          </Show>
        </div>

        <div class="subsurface-site-list">
          <For each={summary().items}>
            {(item) => (
              <div
                class={`subsurface-site-row subsurface-site-row--revealed subsurface-site-row--${item.rewardTier}`}
                data-subsurface-revealed-site={item.siteId}
                data-subsurface-tier={item.rewardTier}
              >
                <div class="subsurface-site-row__head">
                  <div class="subsurface-site-row__title">
                    <strong>{resolveSiteLabel(locationsMap(), item.siteId, zh())}</strong>
                    <span class="subsurface-tier-chip">
                      {item.hasStamp ? `⬡ ${item.label}` : item.label}
                    </span>
                  </div>
                  <button
                    type="button"
                    class="subsurface-action-btn"
                    data-subsurface-locate-btn={item.siteId}
                    onClick={() => handleLocateSite(item.siteId)}
                  >
                    {zh() ? "⊕ 定位" : "⊕ Locate"}
                  </button>
                </div>
                <div class="subsurface-stack-row">
                  <Show when={item.deliveredSummary}>
                    <span class="subsurface-stack-pill subsurface-stack-pill--delivered" data-subsurface-delivered>
                      {zh() ? `已入仓：${humanizeChineseStackSummary(item.deliveredSummary)}` : `Delivered: ${humanizeStackSummaryForUi(item.deliveredSummary, false)}`}
                    </span>
                  </Show>
                  <Show when={item.heldInBufferSummary}>
                    <span class="subsurface-stack-pill subsurface-stack-pill--buffer" data-subsurface-held>
                      {zh() ? `待运缓冲：${humanizeChineseStackSummary(item.heldInBufferSummary)}` : `Output buffer: ${humanizeStackSummaryForUi(item.heldInBufferSummary, false)}`}
                    </span>
                  </Show>
                </div>
              </div>
            )}
          </For>

          <For each={summary().maskedSiteIds}>
            {(siteId) => {
              const receipt = () => surveyStore.getEntry(surveyKey(resolveActiveAgentId(), siteId));
              const siteName = () => resolveSiteLabel(locationsMap(), siteId, zh());
              const safeKey = String(siteId).replace(/[^a-zA-Z0-9_-]/g, "-");
              const receiptId = `subsurface-survey-receipt-${safeKey}`;
              const errorId = `subsurface-survey-error-${safeKey}`;
              const describedBy = () => (receipt().status === KEYED_ACTION_STATES.DISPATCHED
                ? receiptId
                : receipt().status === KEYED_ACTION_STATES.FAILED
                  ? errorId
                  : undefined);
              return (
                <div
                  class="subsurface-site-row subsurface-site-row--masked"
                  data-subsurface-masked-site={siteId}
                >
                  <div class="subsurface-site-row__head">
                    <div class="subsurface-site-row__title">
                      <strong>{siteName()}</strong>
                      <span class="subsurface-tier-chip subsurface-tier-chip--masked">
                        {zh() ? "◎ 待勘探深层岩层" : "◎ Unsurveyed strata"}
                      </span>
                    </div>
                    <div class="subsurface-row-actions">
                      <button
                        type="button"
                        class="subsurface-action-btn"
                        data-subsurface-locate-btn={siteId}
                        onClick={() => handleLocateSite(siteId)}
                      >
                        {zh() ? "⊕ 定位" : "⊕ Locate"}
                      </button>
                      <button
                        type="button"
                        class="subsurface-action-btn subsurface-action-btn--survey"
                        data-subsurface-survey-btn={siteId}
                        disabled={receipt().busy || receipt().status === KEYED_ACTION_STATES.DISPATCHED}
                        aria-busy={receipt().busy ? "true" : undefined}
                        aria-describedby={describedBy()}
                        onClick={() => void handleDispatchSurvey(siteId)}
                      >
                        {receipt().status === KEYED_ACTION_STATES.DISPATCHED
                          ? (zh() ? "✓ 已派发勘探" : "✓ Dispatched")
                          : (zh() ? "📡 派发深层勘探" : "📡 Dispatch Survey")}
                      </button>
                    </div>
                  </div>
                  <Show when={receipt().status === KEYED_ACTION_STATES.DISPATCHED}>
                    <div
                      id={receiptId}
                      class="subsurface-survey-receipt"
                      data-subsurface-survey-receipt={siteId}
                      role="status"
                      aria-live="polite"
                    >
                      {zh()
                        ? `✓ 已向 ${siteName()} 下达 SensorPack 深层地震勘探指令`
                        : `✓ SensorPack subsurface survey dispatched for ${siteName()}`}
                    </div>
                  </Show>
                  <Show when={receipt().status === KEYED_ACTION_STATES.FAILED}>
                    <div
                      id={errorId}
                      class="subsurface-survey-error"
                      data-subsurface-survey-error={siteId}
                      role="alert"
                    >
                      {zh()
                        ? `⚠ 勘探未提交：${receipt().message}`
                        : `⚠ Survey not sent: ${receipt().message}`}
                    </div>
                  </Show>
                </div>
              );
            }}
          </For>
        </div>
      </section>
    </Show>
  );
}
