import { tr } from "./viewer_i18n.js";
import { For, Show, createEffect, createSignal } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { BrowserOrthogonalContinue } from "./browser_orthogonal_continue.jsx";
import { BrowserCanonicalEntry } from "./browser_canonical_entry.jsx";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";
import {
  isPixelWorldFacilityKind,
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
  pixelWorldSelectedEntityLabel,
} from "./pixel_world_identity.js";
import {
  PixelWorldSpatialTargetCard,
  readPixelWorldSpatialInspection,
  resolveSpatialOverlayModule,
  resolveSpatialOverlayTarget,
} from "./pixel_world_spatial_inspection.jsx";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import { FacilityTacticalCard } from "./viewer_command_tactical_cards.jsx";
import { BeaconCrisisInspectorCard } from "./beacon_crisis_inspector_card.jsx";
import { FirstSessionSmelterFocusCard } from "./first_session_smelter_focus_card.jsx";

const MODULE_KIND_ZH = {
  factory: "工业厂房 (factory)",
  power: "能源阵列 (power)",
  radiation_power: "辐射发电阵列 (radiation_power)",
  relay: "通信中继 (relay)",
  relay_beacon: "中继信标塔 (relay_beacon)",
  depot: "仓储微仓 (depot)",
  beacon: "导航信标 (beacon)",
  artifact: "模块制品 (artifact)",
};

function uiLocale() {
  return core.state.uiLocale;
}

export function DetailsPanel(props) {
  const { observeViewerStateRevision, InteractionPanel, EmptyEntityRecoveryCard, DiagnosticDetails } = props;
  observeViewerStateRevision();
  const locale = () => uiLocale();
  const isZh = () => core.isLocaleZh(locale());
  const [canonicalAgentId, setCanonicalAgentId] = createSignal(null);
  const [dismissedError, setDismissedError] = createSignal("");
  createEffect(() => {
    observeViewerStateRevision();
    if (!core.state.lastError) {
      setDismissedError("");
    }
  });
  const gameplaySummary = () => core.buildGameplaySummary(locale());
  const worldScaleSurface = () => core.buildWorldScaleSurface(locale());
  const visibleAgents = () => {
    observeViewerStateRevision();
    const raw = core.entityCollections?.().agents || Object.values(core.state.snapshot?.model?.agents || {});
    return raw
      .filter((candidate) => candidate?.id && core.isAgentVisibleToCurrentSession(candidate.id))
      .sort((a, b) => String(a.id).localeCompare(String(b.id)));
  };
  const spatialInspection = () => {
    observeViewerStateRevision();
    return readPixelWorldSpatialInspection();
  };
  const spatialOverlaySelection = () => {
    const sel = spatialInspection()?.selection;
    return sel && (isPixelWorldFacilityKind(sel.kind) || sel.kind === "industry_aggregate" || sel.kind === "world_event")
      ? sel
      : null;
  };
  const spatialOverlayModule = () =>
    resolveSpatialOverlayModule(spatialOverlaySelection(), spatialInspection()?.renderState, spatialInspection()?.worldView);
  const spatialOverlayTarget = () =>
    resolveSpatialOverlayTarget(
      spatialOverlaySelection(),
      spatialInspection()?.renderState,
      spatialInspection()?.worldView,
      Boolean(spatialInspection()?.worldViewStale),
    );
  const hasActiveSpatialOverlay = () => Boolean(spatialOverlayModule() || spatialOverlayTarget());
  const [showAllAgentPills, setShowAllAgentPills] = createSignal(false);
  const showInlineAgentSwitcher = () =>
    visibleAgents().length > 1 || ((hasActiveSpatialOverlay() || core.state.selectedKind !== "agent") && visibleAgents().length >= 1);
  const displayedAgentPills = () => {
    const all = visibleAgents();
    if (showAllAgentPills() || all.length <= 4) return all;
    const selId = core.state.selectedKind === "agent" ? core.state.selectedId : null;
    const top = all.slice(0, 4);
    if (selId && !top.some((a) => a.id === selId)) {
      const selAg = all.find((a) => a.id === selId);
      if (selAg) return [selAg, ...top.slice(0, 3)];
    }
    return top;
  };
  const worldMetaSummary = () => {
    const physicalTruth = worldScaleSurface().physicalTruth;
    const segments = [];
    if (physicalTruth.worldBoundsLabel) {
      segments.push(
        tr(locale(), "世界边界", "World Bounds") + ` ${physicalTruth.worldBoundsLabel}`,
      );
    }
    const nearestLocation = physicalTruth.nearestLocations[0];
    if (nearestLocation?.distanceLabel) {
      segments.push(
        tr(locale(), "最近距离", "Nearest") + ` ${nearestLocation.distanceLabel}`,
      );
    }
    return segments.length > 0 ? segments.join(" · ") : tr(locale(), "当前未发布世界尺度摘要。", "No world scale summary is published yet.");
  };
  const selectedLabel = () => {
    const overlayMod = spatialOverlayModule();
    if (overlayMod) return pixelWorldReadableModuleLabel(overlayMod, overlayMod.id, isZh());
    const overlayTarget = spatialOverlayTarget();
    if (overlayTarget) return overlayTarget.label;
    if (!core.state.selectedKind || !core.state.selectedId || hiddenSelectedAgent()) {
      return tr(locale(), "未选择", "nothing selected");
    }
    return pixelWorldSelectedEntityLabel(
      core.entityCollections(),
      { kind: core.state.selectedKind, id: core.state.selectedId },
      isZh(),
    );
  };
  const hiddenSelectedAgent = () =>
    !hasActiveSpatialOverlay()
    && core.state.selectedKind === "agent"
    && core.state.selectedId
    && !core.isAgentVisibleToCurrentSession(core.state.selectedId);
  const activeInspectableObject = () =>
    spatialOverlayModule() || spatialOverlayTarget()?.raw || spatialOverlayTarget() || (!hiddenSelectedAgent() ? core.state.selectedObject : null);
  const hasVisibleSelectedObject = () => Boolean(activeInspectableObject());
  const isBeaconOrCrisisSelected = () => !hasActiveSpatialOverlay() && (core.state.selectedKind === "site_beacon" || core.state.selectedKind === "spatial_crisis");
  const isOverlayInspectKind = () => hasActiveSpatialOverlay() || core.state.selectedKind === "module_visual" || isBeaconOrCrisisSelected();
  const selectedModule = () => spatialOverlayModule() || (core.state.selectedKind === "module_visual" ? core.state.selectedObject : null);
  const selectedModuleAnchor = () => {
    const mod = selectedModule();
    const anchor = mod?.anchor;
    if (anchor && typeof anchor === "object") {
      const type = String(anchor.type || "anchor").trim();
      const data = anchor.data || {};
      if (type === "absolute") {
        const position = data.pos || data;
        const prefix = isZh() ? "绝对坐标" : type;
        return `${prefix} · ${core.formatWorldPositionCm(position)}`;
      }
      const id = data.agent_id || data.location_id || data.id;
      return id ? `${type} · ${id}` : type;
    }
    const parts = [];
    if (mod?.location_id) {
      const locObj = core.state.snapshot?.model?.locations?.[mod.location_id];
      parts.push(pixelWorldReadableLocationLabel(locObj, mod.location_id, isZh()));
    }
    if (mod?.pos && typeof mod.pos === "object") {
      parts.push(core.formatWorldPositionCm(mod.pos));
    }
    return parts.length > 0 ? parts.join(" · ") : tr(locale(), "锚点不可用", "Anchor unavailable");
  };
  const selectedModuleKindCopy = () => {
    const rawKind = selectedModule()?.kind || "artifact";
    if (!isZh()) return rawKind;
    return MODULE_KIND_ZH[rawKind] || rawKind;
  };
  const snapshotSummary = () => ({
    config: core.state.snapshot?.config || null,
    counts: {
      agents: Object.keys(core.state.snapshot?.model?.agents || {}).length,
      locations: Object.keys(core.state.snapshot?.model?.locations || {}).length,
      promptProfiles: Object.keys(core.state.snapshot?.model?.agent_prompt_profiles || {}).length,
      executionDebugContexts: Object.keys(core.state.snapshot?.model?.agent_execution_debug_contexts || {}).length,
    },
    metrics: core.state.metrics,
    hostedAccess: core.clone(core.state.hostedAccess),
  });
  const snapshotCounts = () => ({
    agents: Object.keys(core.state.snapshot?.model?.agents || {}).length,
    locations: Object.keys(core.state.snapshot?.model?.locations || {}).length,
    moduleEntities: Object.keys(core.state.snapshot?.model?.module_visual_entities || {}).length,
    promptProfiles: Object.keys(core.state.snapshot?.model?.agent_prompt_profiles || {}).length,
    executionDebugContexts: Object.keys(core.state.snapshot?.model?.agent_execution_debug_contexts || {}).length,
  });
  const hasSnapshotDiagnostics = () =>
    !!core.state.snapshot || !!core.state.metrics || !!core.state.hostedAccess;
  return (
    <div class="stack">
      <div class="badge-row target-lock-bar">
        <div class="target-lock-bar__identity">
          <Badge class="badge badge--accent">{tr(locale(), "当前命令目标", "Current Command Target")}</Badge>
          <Badge>{selectedLabel()}</Badge>
        </div>
        <button
          type="button"
          class={hasVisibleSelectedObject() ? "route-handoff-btn" : "route-handoff-btn route-handoff-btn--primary"}
          data-testid="viewer-command-switch-target"
          onClick={() => focusViewerPanel("viewer-targets-panel")}
        >
          {hasVisibleSelectedObject()
            ? tr(locale(), "切换目标", "Switch Target")
            : tr(locale(), "选择目标 →", "Select Target →")}
        </button>
      </div>
      <Show when={showInlineAgentSwitcher()}>
        <div
          class="pixel-world-focus-agent-switcher details-command-agent-switcher"
          data-testid="details-command-agent-switcher"
          role="group"
          aria-label={tr(locale(), "快速切换可控行动体", "Quick switch controllable agent")}
        >
          <span class="pixel-world-focus-agent-switcher__label">
            {tr(locale(), "直达行动体指挥", "Quick Command Agent")}
          </span>
          <div class="pixel-world-focus-agent-switcher__pills">
            <For each={displayedAgentPills()}>
              {(candidate) => {
                const isActive = () => !hasActiveSpatialOverlay() && core.state.selectedKind === "agent" && core.state.selectedId === candidate.id;
                const label = () => pixelWorldReadableAgentLabel(candidate, candidate.id, isZh());
                return (
                  <button
                    type="button"
                    class={`pixel-world-focus-agent-pill${isActive() ? " pixel-world-focus-agent-pill--active" : ""}`}
                    data-details-agent-pill={candidate.id}
                    aria-pressed={isActive() ? "true" : "false"}
                    onClick={() => {
                      spatialInspection()?.clearOverlay?.();
                      core.applySelection({ kind: "agent", id: candidate.id });
                    }}
                  >
                    {label()}
                  </button>
                );
              }}
            </For>
            <Show when={visibleAgents().length > 4}>
              <button type="button" class="pixel-world-focus-agent-pill" data-testid="details-agent-switcher-expand" aria-expanded={showAllAgentPills() ? "true" : "false"} onClick={() => setShowAllAgentPills((v) => !v)}>
                {showAllAgentPills() ? tr(locale(), "收起", "Less") : `+${visibleAgents().length - displayedAgentPills().length}`}
              </button>
            </Show>
          </div>
        </div>
      </Show>
      <Show when={viewerRuntimeConfig().orthogonalContinue}>
        <BrowserOrthogonalContinue locale={locale} />
      </Show>
      <Show when={!viewerRuntimeConfig().browserGameClient && viewerRuntimeConfig().deploymentMode === "hosted_public_join"}>
        <p role="status">{tr(locale(), "当前部署未提供正式浏览器操作入口。请让部署方核对世界配置、玩家登记、所有者和执行权限。",
          "Browser gameplay is unavailable here. Ask the operator to verify the world configuration, participant entry, owner and executor permissions.")}</p>
      </Show>
      <Show when={viewerRuntimeConfig().browserGameClient && (!props.requireMapAdmission || props.mapPlayer)}>
        <BrowserCanonicalEntry mapPlayer={props.mapPlayer} locale={locale} config={() => viewerRuntimeConfig().browserGameClient}
          delegationPins={viewerRuntimeConfig().orthogonalContinue} onCanonicalAgent={setCanonicalAgentId} />
      </Show>
      <Show when={(() => {
        const fb = gameplaySummary()?.recentFeedback;
        const stage = String(fb?.stage || "").trim().toLowerCase();
        const action = String(fb?.action || "").replace(/^gameplay_action:/, "").trim();
        return fb && action && action !== "request_snapshot" && ["rejected", "expired", "error", "pending", "received", "unknown"].includes(stage) ? fb : null;
      })()}>
        {(fb) => {
          const isFailureStage = () => ["rejected", "expired", "error"].includes(String(fb().stage || "").toLowerCase());
          return (
            <div
              class="event-card"
              role={isFailureStage() ? "alert" : "status"}
              data-testid="details-gameplay-receipt-feedback"
              data-receipt-stage={fb().stage}
              data-receipt-code={fb().code || ""}
            >
              <div class="event-card__title">
                <span>{tr(locale(), "最近玩法回执", "Recent Gameplay Receipt")}</span>
                <Badge class={isFailureStage() ? "badge badge--warn" : "badge badge--accent"}>
                  {fb().codeLabel || fb().stage}
                </Badge>
              </div>
              <div class="event-card__meta">
                {[
                  fb().action ? tr(locale(), `动作：${fb().action}`, `Action: ${fb().action}`) : null,
                  fb().targetAgentId ? tr(locale(), `目标：${fb().targetAgentId}`, `Target: ${fb().targetAgentId}`) : null,
                  fb().requestId ? tr(locale(), `请求：${fb().requestId}`, `Request: ${fb().requestId}`) : null,
                  fb().code ? tr(locale(), `代码：${fb().code}`, `Code: ${fb().code}`) : null,
                ].filter(Boolean).join(" · ")}
              </div>
              <div class="feedback-summary">{fb().reason || fb().effect}</div>
              <Show when={fb().hint || gameplaySummary()?.narrativeNextStep}>
                <div class="feedback-detail">{fb().hint || gameplaySummary()?.narrativeNextStep}</div>
              </Show>
            </div>
          );
        }}
      </Show>
      <Show
        when={!hiddenSelectedAgent() && !isOverlayInspectKind()}
        fallback={
          <Show when={!isOverlayInspectKind()}>
            <EmptyState>
              {canonicalAgentId()
                ? tr(
                  locale(),
                  `已通过正式参与者入口绑定行动体 ${canonicalAgentId()}；请直接在上方首局与执行会话面板操作。`,
                  `Bound to canonical Agent ${canonicalAgentId()}; operate it through the first-session panel above.`,
                )
                : gameplaySummary()?.participantEntry?.active
                ? `${tr(locale(), "当前账号还没有可控 Agent。", "The current account has no controllable Agent yet. ")}${gameplaySummary().participantEntry.summary}`
                : tr(
                  locale(),
                  "当前账号还没有可控 Agent。请先完成认领或等待自己的 Agent 绑定同步。",
                  "The current account has no controllable Agent yet. Claim one or wait for your own Agent binding to sync.",
                )}
            </EmptyState>
          </Show>
        }
      >
        <InteractionPanel />
      </Show>
      <Show when={isBeaconOrCrisisSelected()}>
        <BeaconCrisisInspectorCard locale={locale} />
      </Show>
      <Show when={selectedModule()}>
        {(module) => (
          <>
            <FacilityTacticalCard module={selectedModule} locale={locale} renderState={() => spatialInspection()?.renderState || null} onSelectTarget={(target) => { spatialInspection()?.clearOverlay?.(); core.applySelection(target); }} />
            <FirstSessionSmelterFocusCard module={selectedModule} locale={locale} projectedProfile={() => gameplaySummary()?.industrialStarterProfile || null} />
            <div class="viewer-module-details viewer-module-details--compact" data-viewer-module-details="true">
              <div class="viewer-module-details__top">
                <span class="viewer-module-details__heading">{tr(locale(), "模块明细", "Module Details")}</span>
                <span class="sr-only">{pixelWorldReadableModuleLabel(module(), module().id, isZh())}</span>
                <Show when={module().module_id}>
                  <Badge class="badge badge--diagnostic">{isZh() ? `所属模块 ${module().module_id}` : `module=${module().module_id}`}</Badge>
                </Show>
              </div>
              <div class="feedback-detail"><strong>{tr(locale(), "类型", "Kind")}</strong>: {selectedModuleKindCopy()}</div>
              <div class="feedback-detail sr-only"><strong>{tr(locale(), "标签", "Label")}</strong>: {pixelWorldReadableModuleLabel(module(), module().id, isZh())}</div>
              <div class="feedback-detail"><strong>{tr(locale(), "锚点", "Anchor")}</strong>: {selectedModuleAnchor()}</div>
            </div>
          </>
        )}
      </Show>
      <Show when={spatialOverlayTarget()}>
        <PixelWorldSpatialTargetCard
          target={spatialOverlayTarget}
          locale={locale}
          onLocate={(ref) => spatialInspection()?.locate?.(ref)}
          onDrilldown={(agg) => spatialInspection()?.drilldown?.(agg)}
          onEventFeed={(ev) => spatialInspection()?.eventFeed?.(ev)}
        />
      </Show>
      <Show when={!hasVisibleSelectedObject() && isOverlayInspectKind() && !isBeaconOrCrisisSelected()}>
        {gameplaySummary()?.blockerKind === "runtime_snapshot_empty_entities"
          ? (
            <EmptyEntityRecoveryCard
              locale={locale()}
              gameplay={gameplaySummary}
              title={tr(locale(), "对象明细暂时不可用", "Object Details Are Temporarily Unavailable")}
            />
          )
          : <EmptyState>{tr(locale(), "请先从「目标」选择一个行动体或地点。", "Select an agent or location from Targets first.")}</EmptyState>}
      </Show>
      <details class="diagnostic details-world-scale-disclosure" data-testid="details-world-scale-disclosure">
        <summary class="diagnostic-summary-row">
          <span>{tr(locale(), "原始对象与世界尺度诊断", "Raw Object & World Scale Diagnostics")}</span>
          <Badge class="badge badge--diagnostic">
            {tr(locale(), `${snapshotCounts().agents} 行动体 · ${snapshotCounts().locations} 地点`, `${snapshotCounts().agents} agents · ${snapshotCounts().locations} locs`)}
          </Badge>
        </summary>
        <div class="stack flow-top">
          <Show when={activeInspectableObject()}>
            {(selected) => (
              <DiagnosticDetails
                locale={locale()}
                label={tr(locale(), "展开对象原始明细", "Expand Raw Object Details")}
                value={() => core.clone(selected())}
              />
            )}
          </Show>
          <div class="details-world-scale-footer">
            <div class="details-world-scale-footer__row">
              <span class="details-world-scale-footer__title">{tr(locale(), "世界规模", "World Scale")}</span>
              <div class="badge-row" data-testid="viewer-world-scale-summary-badges">
                <Badge>{tr(locale(), `行动体 ${snapshotCounts().agents}`, `Agents ${snapshotCounts().agents}`)}</Badge>
                <Badge>{tr(locale(), `地点 ${snapshotCounts().locations}`, `Locations ${snapshotCounts().locations}`)}</Badge>
                <Show when={snapshotCounts().moduleEntities > 0}>
                  <Badge>{tr(locale(), `设施 ${snapshotCounts().moduleEntities}`, `Facilities ${snapshotCounts().moduleEntities}`)}</Badge>
                </Show>
              </div>
            </div>
            <div class="feedback-detail details-world-scale-footer__meta">{worldMetaSummary()}</div>
            <Show when={hasSnapshotDiagnostics()}>
              <DiagnosticDetails
                locale={locale()}
                label={tr(locale(), "展开原始快照诊断", "Expand Raw Snapshot Diagnostics")}
                value={snapshotSummary}
              >
                <div class="badge-row command-surface__diagnostic-strip">
                  <Badge class="badge badge--diagnostic">{`promptProfiles=${snapshotCounts().promptProfiles}`}</Badge>
                  <Badge class="badge badge--diagnostic">{`debugContexts=${snapshotCounts().executionDebugContexts}`}</Badge>
                  <Badge class="badge badge--diagnostic">snapshot.config.space</Badge>
                </div>
              </DiagnosticDetails>
            </Show>
          </div>
        </div>
      </details>
      <Show when={core.state.lastError && core.state.lastError !== dismissedError()}>
        <div role="alert" data-testid="details-last-error-alert">
          <div class="toolbar">
            <div class="panel__title panel__title--danger">{tr(locale(), "最近错误", "Last Error")}</div>
            <button
              type="button"
              class="secondary"
              data-testid="details-dismiss-last-error"
              onClick={() => setDismissedError(String(core.state.lastError || ""))}
            >
              {tr(locale(), "清除错误", "Dismiss error")}
            </button>
          </div>
          <pre class="json">{core.state.lastError}</pre>
        </div>
      </Show>
    </div>
  );
}
