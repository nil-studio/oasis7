import { Show, createSignal } from "solid-js";
import * as core from "./legacy_core.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { CalloutCard, EntityListPendingState } from "./viewer_ui_cards.jsx";
import { TargetListWindow, createTargetListProjection } from "./target_list_window.jsx";
import { AgentActivitySurface } from "./agent_activity_surface.jsx";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import { pixelWorldSelectedEntityLabel } from "./pixel_world_identity.js";
import {
  gameplayActionButtonBusyAttrs,
  gameplayActionButtonClass,
  gameplayActionButtonDisabled,
  gameplayActionDisabledReason,
  gameplayActionDisplayLabel,
} from "./viewer_gameplay_action_helpers.js";

function uiLocale() { return core.state.uiLocale; }
function tr(locale, zh, en) {
  return core.isLocaleZh(locale) ? zh : en;
}

export function TargetsPanel(props) {
  const { lists, filterKey, scopeKey } = createTargetListProjection(core, props.observeViewerStateRevision);
  const locale = () => uiLocale();
  const gameplaySummary = () => core.buildGameplaySummary(locale());
  const firstAgentClaimAction = () =>
    (gameplaySummary()?.availableActions || []).find((action) => action.actionId === "claim_first_agent");
  const firstAgentClaimWaiting = () => Boolean(gameplayActionDisabledReason(firstAgentClaimAction(), gameplaySummary(), locale()));
  const hasSnapshot = () => Boolean(core.state.snapshot);
  const hasActiveFilter = () => String(filterKey() || "").trim().length > 0;
  const clearTargetFilter = () => {
    core.setSelectedSearch("");
    document.getElementById("entity-search")?.focus();
  };
  const [activeCategory, setActiveCategory] = createSignal("all");
  const resolveLocationLabel = (locationId) => {
    const id = String(locationId || "").trim();
    if (!id) {
      return "-";
    }
    const loc = core.state.snapshot?.model?.locations?.[id];
    return loc?.name || loc?.label || id;
  };
  const myBoundAgentId = () => {
    props.observeViewerStateRevision();
    const id = String(core.state.auth?.boundAgentId || "").trim();
    if (!id || !core.state.snapshot?.model?.agents?.[id] || !core.isAgentVisibleToCurrentSession(id)) {
      return null;
    }
    return id;
  };
  const isMyAgentSelected = () => {
    const boundId = myBoundAgentId();
    return Boolean(boundId && isSelectedTarget("agent", boundId));
  };
  const selectMyBoundAgent = () => {
    const boundId = myBoundAgentId();
    if (!boundId) {
      return;
    }
    if (activeCategory() === "location") {
      setActiveCategory("all");
    }
    if (hasActiveFilter() && !lists().agents.some((agent) => agent.id === boundId)) {
      core.setSelectedSearch("");
    }
    core.applySelection({ kind: "agent", id: boundId });
  };
  const selectedLabel = () => {
    props.observeViewerStateRevision();
    if (!core.state.selectedKind || !core.state.selectedId) {
      return null;
    }
    if (core.state.selectedKind === "agent" && !core.isAgentVisibleToCurrentSession(core.state.selectedId)) {
      return null;
    }
    return pixelWorldSelectedEntityLabel(
      core.entityCollections(),
      { kind: core.state.selectedKind, id: core.state.selectedId },
      core.isLocaleZh(locale()),
    );
  };
  const isSelectedTarget = (kind, id) => {
    props.observeViewerStateRevision();
    return core.state.selectedKind === kind && core.state.selectedId === id;
  };

  return (
    <div class="stack">
      <Show
        when={selectedLabel()}
        fallback={
          <EmptyState>
            {tr(
              locale(),
              "先在 Targets 中锁定一个行动体或地点，再回到世界查看局势；指挥面板只处理当前选中的目标。",
              "Lock onto an agent or location in Targets first, then read the world; the command surface handles only the selected target.",
            )}
          </EmptyState>
        }
      >
        {(selected) => (
          <div class="badge-row target-lock-bar">
            <div class="target-lock-bar__identity">
              <Badge class="badge badge--accent">{tr(locale(), "已锁定目标", "Locked Target")}</Badge>
              <Badge>{selected()}</Badge>
            </div>
            <button
              type="button"
              class="route-handoff-btn route-handoff-btn--primary"
              data-testid="viewer-targets-open-command"
              onClick={() => focusViewerPanel("viewer-details-panel")}
            >
              {tr(locale(), "进入指令 →", "Open Command →")}
            </button>
          </div>
        )}
      </Show>
      <Show when={firstAgentClaimAction()}>
        {(action) => (
          <CalloutCard
            title={tr(locale(), "认领第一个 Agent", "Claim Your First Agent")}
            badge={firstAgentClaimWaiting() ? "waiting" : "ready"}
            badgeClass={firstAgentClaimWaiting() ? "badge badge--accent" : "badge badge--good"}
            variant={firstAgentClaimWaiting() ? "warn" : null}
          >
            <div class="feedback-summary">
              {gameplayActionDisabledReason(action(), gameplaySummary(), locale())
                || tr(
                  locale(),
                  "当前账户尚未绑定个人 Agent；可使用已发布的认领入口，提交并同步后核对个人归属。",
                  "This account has no bound personal Agent. Use the published claim action, then verify personal ownership after submission and sync.",
                )}
            </div>
            <Show when={firstAgentClaimWaiting()}>
              <props.StarterOcOnboardingPanel
                gameplay={gameplaySummary()}
                locale={locale()}
                waitingForFirstAgent={true}
              />
            </Show>
            <div class="toolbar">
              <button
                class={gameplayActionButtonClass(action())}
                aria-busy={gameplayActionButtonBusyAttrs(action())}
                disabled={gameplayActionButtonDisabled(action(), gameplaySummary(), locale())}
                onClick={() => props.renderGameplayAction(action())}
              >
                {gameplayActionDisplayLabel(action(), locale())}
              </button>
            </div>
          </CalloutCard>
        )}
      </Show>
      <div class="field">
        <div class="search-label-row">
          <label for="entity-search">{tr(locale(), "筛选目标", "Filter targets")}</label>
          <span class="search-shortcut-hint" aria-hidden="true">
            <kbd class="search-shortcut-kbd">/</kbd>
            <span>{tr(locale(), "快速定位", "Quick filter")}</span>
          </span>
        </div>
        <div class="search-input-row">
          <input
            id="entity-search"
            type="search"
            aria-keyshortcuts="/"
            placeholder={tr(locale(), "搜索行动体或地点", "Search agents or locations")}
            value={filterKey()}
            onInput={(event) => core.setSelectedSearch(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (
                event.key === "Escape"
                && !event.isComposing
                && event.keyCode !== 229
                && hasActiveFilter()
              ) {
                event.preventDefault();
                core.setSelectedSearch("");
              }
            }}
          />
          <Show when={hasActiveFilter()}>
            <button
              type="button"
              class="search-clear-btn"
              data-testid="viewer-clear-entity-search"
              aria-label={tr(locale(), "清空目标筛选", "Clear target filter")}
              onClick={clearTargetFilter}
            >
              {tr(locale(), "清空", "Clear")}
            </button>
          </Show>
        </div>
      </div>
      <div class="targets-category-tabs" data-testid="viewer-targets-category-tabs" role="group" aria-label={tr(locale(), "目标分类筛选", "Target category filter")}>
        <button
          type="button"
          class={activeCategory() === "all" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
          data-testid="viewer-targets-tab-all"
          aria-pressed={activeCategory() === "all" ? "true" : "false"}
          onClick={() => setActiveCategory("all")}
        >
          {`${tr(locale(), "全部", "All")} (${lists().agents.length + lists().locations.length})`}
        </button>
        <button
          type="button"
          class={activeCategory() === "agent" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
          data-testid="viewer-targets-tab-agent"
          aria-pressed={activeCategory() === "agent" ? "true" : "false"}
          onClick={() => setActiveCategory("agent")}
        >
          {`${tr(locale(), "行动体", "Agents")} (${lists().agents.length})`}
        </button>
        <button
          type="button"
          class={activeCategory() === "location" ? "targets-category-tab targets-category-tab--active" : "targets-category-tab"}
          data-testid="viewer-targets-tab-location"
          aria-pressed={activeCategory() === "location" ? "true" : "false"}
          onClick={() => setActiveCategory("location")}
        >
          {`${tr(locale(), "地点", "Locations")} (${lists().locations.length})`}
        </button>
        <Show when={myBoundAgentId()}>
          <button
            type="button"
            class={isMyAgentSelected() ? "targets-my-agent-btn targets-my-agent-btn--active" : "targets-my-agent-btn"}
            data-testid="viewer-targets-select-my-agent"
            aria-pressed={isMyAgentSelected() ? "true" : "false"}
            onClick={selectMyBoundAgent}
          >
            {isMyAgentSelected()
              ? tr(locale(), "已锁定我的 Agent", "My Agent Locked")
              : tr(locale(), "定位我的 Agent", "Select My Agent")}
          </button>
        </Show>
      </div>
      <Show when={activeCategory() !== "location"}>
      <div>
        <div class="panel__title panel__title--spaced">{tr(locale(), "行动体", "Agents")}</div>
        <div class="list">
          <Show
            when={lists().agents.length > 0}
            fallback={
              !hasSnapshot()
                ? <EntityListPendingState locale={locale()} label={tr(locale(), "行动体", "agents")} />
                : hasActiveFilter()
                  ? (
                    <EmptyState class="filter-empty-state">
                      <span>{tr(locale(), "没有匹配当前筛选条件的行动体。", "No agents match the current filter.")}</span>
                      <button
                        type="button"
                        class="route-handoff-btn"
                        data-testid="viewer-clear-agents-filter"
                        onClick={clearTargetFilter}
                      >
                        {tr(locale(), "清空筛选", "Clear filter")}
                      </button>
                    </EmptyState>
                  )
                  : <EmptyState>{tr(locale(), "当前快照里没有行动体。", "No agents in current snapshot.")}</EmptyState>
            }
          >
            <TargetListWindow items={lists().agents} filterKey={filterKey()} scopeKey={scopeKey()} locale={locale()} kind="agent">
              {(agent, index) => {
                const status = () => props.describeAgentSessionStatus(agent().id, locale());
                const displayName = () => agent().name || agent().label || agent().id;
                return (
                  <button
                    class="list-item"
                    data-testid={index() === 0 ? "viewer-playthrough-select-agent" : `viewer-select-agent-${agent().id}`}
                    data-select-kind="agent"
                    data-select-id={agent().id}
                    data-agent-session-status={status().kind}
                    data-selected={isSelectedTarget("agent", agent().id)}
                    aria-pressed={isSelectedTarget("agent", agent().id) ? "true" : "false"}
                    onClick={() => core.applySelection({ kind: "agent", id: agent().id })}
                  >
                    <div class="list-item__header">
                      <div class="list-item__title">{displayName()}</div>
                      <Show when={isSelectedTarget("agent", agent().id)}>
                        <span class="list-item__selected-label">{tr(locale(), "已选中", "Selected")}</span>
                      </Show>
                    </div>
                    <div class="list-item__meta"><span class="entity-id">{agent().id}</span></div>
                    <div class="badge-row">
                      <Badge class={status().badgeClass}>{status().badge}</Badge>
                      <Show when={status().binding.playerId && status().kind === "other_bound"}>
                        <Badge>{`${tr(locale(), "归属账号", "Owner")}: ${status().binding.playerId}`}</Badge>
                      </Show>
                    </div>
                    <div class="list-item__meta">
                      {`${tr(locale(), "地点", "Location")}: ${resolveLocationLabel(agent().location_id)} · ${tr(locale(), "资源", "Resources")}: ${props.renderResourceSummary(agent().resources)}`}
                    </div>
                    <AgentActivitySurface activity={agent().activity} locale={locale()} />
                    <div class="list-item__meta">{status().detail}</div>
                  </button>
                );
              }}
            </TargetListWindow>
          </Show>
        </div>
      </div>
      </Show>
      <Show when={activeCategory() !== "agent"}>
      <div>
        <div class="panel__title panel__title--spaced">{tr(locale(), "地点", "Locations")}</div>
        <div class="list">
          <Show
            when={lists().locations.length > 0}
            fallback={
              !hasSnapshot()
                ? <EntityListPendingState locale={locale()} label={tr(locale(), "地点", "locations")} />
                : hasActiveFilter()
                  ? (
                    <EmptyState class="filter-empty-state">
                      <span>{tr(locale(), "没有匹配当前筛选条件的地点。", "No locations match the current filter.")}</span>
                      <button
                        type="button"
                        class="route-handoff-btn"
                        data-testid="viewer-clear-locations-filter"
                        onClick={clearTargetFilter}
                      >
                        {tr(locale(), "清空筛选", "Clear filter")}
                      </button>
                    </EmptyState>
                  )
                  : <EmptyState>{tr(locale(), "当前快照里没有地点。", "No locations in current snapshot.")}</EmptyState>
            }
          >
            <TargetListWindow items={lists().locations} filterKey={filterKey()} scopeKey={scopeKey()} locale={locale()} kind="location">
              {(location) => (
                <button
                  class="list-item"
                  data-testid={`viewer-select-location-${location().id}`}
                  data-select-kind="location"
                  data-select-id={location().id}
                  data-selected={isSelectedTarget("location", location().id)}
                  aria-pressed={isSelectedTarget("location", location().id) ? "true" : "false"}
                  onClick={() => core.applySelection({ kind: "location", id: location().id })}
                >
                  <div class="list-item__header">
                    <div class="list-item__title">{location().name || location().id}</div>
                    <Show when={isSelectedTarget("location", location().id)}>
                      <span class="list-item__selected-label">{tr(locale(), "已选中", "Selected")}</span>
                    </Show>
                  </div>
                  <div class="list-item__meta"><span class="entity-id">{location().id}</span></div>
                  <div class="list-item__meta">
                    {`${tr(locale(), "半径", "Radius")}: ${
                      core.formatPhysicalDistanceCm(location().profile?.radius_cm, locale()) || "-"
                    } · ${tr(locale(), "资源", "Resources")}: ${props.renderResourceSummary(location().resources)}`}
                  </div>
                </button>
              )}
            </TargetListWindow>
          </Show>
        </div>
      </div>
      </Show>
    </div>
  );
}
