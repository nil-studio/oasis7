import { createSignal, For, Show } from "solid-js";
import { compareUnsignedDecimal } from "./world_feed_state.js";
import { pixelWorldMajorEventPresentation } from "./pixel_world_presentation.js";
import { pixelWorldReadableModuleLabel } from "./pixel_world_identity.js";
import { AsyncReliefEchoList } from "./cliffhanger_relief_surface.jsx";

function readFeed(props) {
  return typeof props.feed === "function" ? props.feed() : props.feed || {};
}

function readableModuleLabel(module, locale) {
  return pixelWorldReadableModuleLabel(
    module,
    module?.id,
    String(locale).trim().toLowerCase().startsWith("zh"),
  );
}

function statusCopy(locale, tr, status) {
  const copy = {
    loading: ["正在加载世界动态…", "Loading world activity…"],
    ready: ["环境上下文已更新", "Ambient context updated"],
    empty: ["暂无世界动态", "No world activity yet"],
    replay: ["回放上下文", "Replay context"],
    gap: ["世界动态已过期", "World activity is stale"],
    unavailable: ["世界动态不可用", "World activity unavailable"],
  }[status] || ["世界动态不可用", "World activity unavailable"];
  return tr(locale, copy[0], copy[1]);
}

function statusBadgeLabel(locale, tr, status) {
  const copy = {
    loading: ["同步中", "SYNCING"],
    ready: ["实时", "LIVE"],
    empty: ["暂无动态", "NO EVENTS"],
    replay: ["回放", "REPLAY"],
    gap: ["断档", "GAP"],
    unavailable: ["不可用", "UNAVAILABLE"],
  }[status] || ["不可用", "UNAVAILABLE"];
  return tr(locale, copy[0], copy[1]);
}

function statusBadgeClass(status) {
  const stateClass = `world-feed__status-badge world-feed__status-badge--${status || "unknown"}`;
  if (status === "ready") return `badge badge--accent ${stateClass}`;
  if (status === "replay") return `badge badge--accent ${stateClass}`;
  if (status === "gap" || status === "unavailable") return `badge badge--warn ${stateClass}`;
  return `badge ${stateClass}`;
}

function reasonCopy(locale, tr, feed) {
  if (feed.status === "gap") {
    if (feed.gapReason === "event_identity_conflict") {
      return tr(
        locale,
        "运行时发现同一世界事件身份对应互相冲突的载荷。已清除动态，必须重新加载权威快照。",
        "The runtime found conflicting payloads for the same world-event identity. The feed was cleared; reload the authoritative snapshot.",
      );
    }
    const reason = String(feed.gapReason || "cursor_invalid").replace(/_/g, " ");
    return tr(
      locale,
      `游标或历史分叉不连续（${reason}）。已停止追加，必须重新加载权威快照。`,
      `The cursor or history is discontinuous (${reason}). Appending stopped; reload the authoritative snapshot.`,
    );
  }
  if (feed.status === "unavailable") {
    const reason = String(feed.unavailableReason || "source_unavailable").replace(/_/g, " ");
    return tr(
      locale,
      `运行时没有提供可验证的世界动态（${reason}）。`,
      `The runtime did not provide a verifiable World Feed (${reason}).`,
    );
  }
  if (feed.status === "replay") {
    return tr(locale, "这是游标回放上下文，不代表玩家动作成功。", "This is cursor replay context; it does not prove a player action succeeded.");
  }
  if (feed.status === "ready") {
    return tr(locale, "环境动态仅作上下文呈现；因果仍以行动回执为准。", "Ambient activity is context only; Action Receipt remains the causal source.");
  }
  return null;
}

function normalizeEventKindKey(rawKind) {
  return String(rawKind || "")
    .trim()
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1_$2")
    .replace(/[^a-zA-Z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .toLowerCase();
}

function eventKindLabel(event, locale, tr) {
  const snakeKey = normalizeEventKindKey(event?.kind || "world_update");
  const known = {
    snapshot_created: ["世界快照", "World snapshot"],
    resource_change: ["资源变化", "Resource change"],
    resource_transfer: ["资源转移", "Resource transfer"],
    build_queue: ["建造队列", "Build queue"],
    agent_spoke: ["行动体动态", "Agent activity"],
    crisis_spawned: ["危机发生", "Crisis started"],
    crisis_resolved: ["危机解决", "Crisis resolved"],
    crisis_timed_out: ["危机超时", "Crisis timed out"],
    major_world_event: ["重大世界事件", "Major world event"],
    module_visual_entity_upserted: ["模块标记已发布", "Module marker published"],
    module_visual_entity_removed: ["模块标记已移除", "Module marker removed"],
  }[snakeKey];
  if (known) return tr(locale, known[0], known[1]);
  if (!snakeKey) return tr(locale, "世界更新", "World update");
  return snakeKey
    .replace(/_/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
}

function isCrisisFeedEvent(event) {
  const snakeKey = normalizeEventKindKey(event?.kind);
  return Boolean(
    event?.major_event?.category === "crisis"
      || snakeKey.includes("crisis")
      || (Number(event?.major_event?.severity) || 0) >= 4,
  );
}

function eventLogicalTick(event) {
  const raw = event?.major_event?.logical_time ?? event?.logical_time;
  return raw !== null && raw !== undefined && raw !== "" ? raw : null;
}

function majorEventStatusCopy(event, locale) {
  return pixelWorldMajorEventPresentation(event?.major_event, locale).label;
}

function WorldFeedPanel(props) {
  const [categoryFilter, setCategoryFilter] = createSignal("all");
  const locale = () => (typeof props.locale === "function" ? props.locale() : props.locale || "en");
  const tr = (localeValue, zh, en) => (typeof props.tr === "function" ? props.tr(localeValue, zh, en) : en);
  const feed = () => readFeed(props);
  // Render the timeline in event-sequence order even when a replay or fixture
  // provides events out of order. The copy keeps the runtime array immutable.
  const presentationEvents = () => [...(feed().events || [])].sort(
    (left, right) => compareUnsignedDecimal(left?.event_seq, right?.event_seq),
  );
  const crisisEvents = () => presentationEvents().filter((event) => isCrisisFeedEvent(event));
  const opsEvents = () => presentationEvents().filter((event) => !isCrisisFeedEvent(event));
  const visibleEvents = () => {
    const activeFilter = categoryFilter();
    if (activeFilter === "crisis") return crisisEvents();
    if (activeFilter === "ops") return opsEvents();
    return presentationEvents();
  };
  const status = () => String(feed().status || "unavailable");
  const statusLabel = () => statusCopy(locale(), tr, status());
  const summaryStatusLabel = () => statusBadgeLabel(locale(), tr, status());
  const latestEvent = () => presentationEvents().at(-1) || null;
  const shouldReload = () => status() !== "unavailable"
    && Boolean(feed().snapshotReloadRequired || status() === "gap");

  return (
    <details
      id="viewer-world-feed"
      class="panel panel--world-feed"
      data-viewer-overlay="feed"
      data-viewer-surface="world-feed"
      data-world-feed-status={status()}
      aria-live="polite"
    >
      <summary
        class="panel__header panel__header--stack world-feed__summary"
        data-world-feed-latest={latestEvent()?.event_seq == null ? undefined : String(latestEvent().event_seq)}
      >
        <div class="panel__eyebrow">{tr(locale(), "环境上下文", "Ambient Context")}</div>
        <div class="world-feed__summary-line">
          <div class="panel__title">{tr(locale(), "世界动态", "World Feed")}</div>
          <div class="world-feed__summary-badges">
            <Show when={presentationEvents().length > 0}>
              <span class="badge world-feed__count-badge" data-testid="world-feed-event-count">
                {tr(
                  locale(),
                  `${presentationEvents().length} 条动态`,
                  `${presentationEvents().length} ${presentationEvents().length === 1 ? "event" : "events"}`,
                )}
              </span>
            </Show>
            <span class={statusBadgeClass(status())} data-world-feed-summary-status={status()}>{summaryStatusLabel()}</span>
          </div>
        </div>
        <div class="panel__meta-copy">
          {tr(locale(), "只读的运行时环境投影；不会替代行动回执，也不会证明玩家动作成功。", "Read-only runtime context; it never replaces Action Receipt or proves a player action succeeded.")}
        </div>
        <Show
          when={latestEvent()}
          fallback={(
            <div class="world-feed__latest world-feed__latest--empty" data-world-feed-latest-empty="true">
              {status() === "loading"
                ? tr(locale(), "等待最新环境动态。", "Waiting for the latest ambient activity.")
                : status() === "unavailable"
                  ? tr(locale(), "最新环境动态不可用。", "The latest ambient activity is unavailable.")
                  : tr(locale(), "暂无最新环境动态。", "No latest ambient activity is available.")}
            </div>
          )}
        >
          <div class="world-feed__latest" data-world-feed-latest="true">
            <span class="world-feed__latest-copy">{`${tr(locale(), "最新", "Latest")}: ${latestEvent().summary} · ${eventKindLabel(latestEvent(), locale(), tr)}`}</span>
          </div>
        </Show>
      </summary>
      <div class="panel__body world-feed__body">
        <div class="world-feed__status-row">
          <span class={statusBadgeClass(status())}>{statusLabel()}</span>
          <Show when={feed().worldId}>
            <span class="badge">{tr(locale(), `世界 ${feed().worldId}`, `world=${feed().worldId}`)}</span>
          </Show>
          <Show when={feed().reorgEpoch != null}>
            <span class="badge">{tr(locale(), `纪元 ${feed().reorgEpoch}`, `epoch=${feed().reorgEpoch}`)}</span>
          </Show>
          <button
            type="button"
            class="world-feed__collapse-btn"
            data-testid="world-feed-collapse"
            onClick={(event) => {
              const details = event.currentTarget.closest("details");
              if (details) {
                details.open = false;
                details.querySelector("summary")?.focus();
              }
            }}
          >
            {tr(locale(), "收起", "Collapse")}
          </button>
        </div>
        <Show when={reasonCopy(locale(), tr, feed())}>
          <div class="feedback-detail world-feed__notice">{reasonCopy(locale(), tr, feed())}</div>
        </Show>
        <Show when={shouldReload()}>
          <div class="toolbar world-feed__recovery">
            <button
              type="button"
              data-world-feed-action="reload-authoritative-snapshot"
              onClick={() => props.onReloadSnapshot?.()}
            >
              {tr(locale(), "重新加载权威快照", "Reload authoritative snapshot")}
            </button>
          </div>
        </Show>
        <Show when={status() === "unavailable"}>
          <div class="toolbar world-feed__recovery">
            <button
              type="button"
              data-world-feed-action="retry-world-feed"
              onClick={() => props.onRetryFeed?.()}
            >
              {tr(locale(), "重试世界动态", "Retry World Feed")}
            </button>
          </div>
        </Show>
        <Show when={presentationEvents().length >= 2}>
          <div
            class="world-feed__filters"
            role="group"
            aria-label={tr(locale(), "世界动态分类筛选", "Filter world feed events")}
          >
            <button
              type="button"
              class="world-feed__filter-pill"
              data-world-feed-filter="all"
              aria-pressed={categoryFilter() === "all" ? "true" : "false"}
              onClick={() => setCategoryFilter("all")}
            >
              {tr(locale(), `全部 (${presentationEvents().length})`, `All (${presentationEvents().length})`)}
            </button>
            <button
              type="button"
              class="world-feed__filter-pill world-feed__filter-pill--crisis"
              data-world-feed-filter="crisis"
              aria-pressed={categoryFilter() === "crisis" ? "true" : "false"}
              onClick={() => setCategoryFilter("crisis")}
            >
              {tr(locale(), `危机告警 (${crisisEvents().length})`, `Alerts (${crisisEvents().length})`)}
            </button>
            <button
              type="button"
              class="world-feed__filter-pill"
              data-world-feed-filter="ops"
              aria-pressed={categoryFilter() === "ops" ? "true" : "false"}
              onClick={() => setCategoryFilter("ops")}
            >
              {tr(locale(), `产线与行动 (${opsEvents().length})`, `Ops & Agents (${opsEvents().length})`)}
            </button>
          </div>
        </Show>
        <Show
          when={presentationEvents().length > 0}
          fallback={
            <div class="world-feed__empty" data-world-feed-empty="true">
              {status() === "loading"
                ? tr(locale(), "正在等待世界动态流响应…", "Waiting for a world_feed/v1 response…")
                : status() === "empty"
                  ? tr(
                    locale(),
                    "权威运行时尚未发布世界更新中的事件。此动态仅作上下文；请继续当前玩家目标，下一次权威世界更新后动态会刷新。",
                    "No authoritative world update has published events yet. This feed is context only—continue your Player goal; the feed will update after the next authoritative world update.",
                  )
                  : status() === "unavailable"
                    ? tr(locale(), "重试世界动态以检查最新环境动态。", "Retry World Feed to check for the latest ambient activity.")
                    : tr(locale(), "没有可显示的环境事件。", "No ambient events are available to display.")}
            </div>
          }
        >
          <div class="event-list world-feed__events" data-world-feed-events="true">
            <Show
              when={visibleEvents().length > 0}
              fallback={(
                <div class="world-feed__empty" data-world-feed-filter-empty="true">
                  {tr(locale(), "该分类下暂无世界动态。", "No world activity in this category.")}
                </div>
              )}
            >
              <For each={visibleEvents()}>
                {(event) => {
                  const tickVal = () => eventLogicalTick(event);
                  const moduleEntity = () => props.resolveModuleVisualEntity?.(event) || null;
                  const anchorTarget = () => (moduleEntity() ? null : (props.resolveAnchorEntity?.(event) || null));
                  return (
                    <article
                      class={`event-card world-feed__event${event.major_event ? ` world-feed__event--major ${pixelWorldMajorEventPresentation(event.major_event, locale()).shape.split(" ").map((token) => `world-feed__event--${token}`).join(" ")}` : ""}`}
                      data-world-feed-event={event.event_seq}
                      data-world-feed-major-event={event.major_event ? event.event_seq : undefined}
                      data-major-event-category={event.major_event?.category}
                      data-major-event-lifecycle={event.major_event?.lifecycle}
                      data-major-event-severity={event.major_event?.severity}
                    >
                      <div class="event-card__header">
                        <div class="event-card__title">{event.summary}</div>
                        <div class="world-feed__event-badges">
                          <Show when={tickVal() !== null}>
                            <span class="badge badge--accent world-feed__tick-badge" data-world-feed-event-tick={String(tickVal())}>
                              {tr(locale(), `世界 Tick ${tickVal()}`, `tick=${tickVal()}`)}
                            </span>
                          </Show>
                          <span class="badge">{`#${event.event_seq}`}</span>
                        </div>
                      </div>
                      <div class="event-card__meta">{eventKindLabel(event, locale(), tr)}</div>
                      <Show when={event.major_event}>
                        <div
                          class="feedback-detail world-feed__major-event-status"
                          data-major-event-status={pixelWorldMajorEventPresentation(event.major_event, locale()).shape}
                          role={event.major_event.freshness === "current" && status() === "ready" ? "status" : undefined}
                          aria-live={event.major_event.freshness === "current" && status() === "ready" ? "polite" : undefined}
                        >
                          {majorEventStatusCopy(event, locale())}
                        </div>
                      </Show>
                      <Show when={event.receipt_ref != null}>
                        <a
                          data-world-feed-receipt-ref={event.receipt_ref}
                          class="world-feed__receipt-link"
                          href={`#viewer-action-receipt`}
                        >
                          {tr(locale(), `查看明确回执 ${event.receipt_ref}`, `View explicit receipt ${event.receipt_ref}`)}
                        </a>
                      </Show>
                      <div class="world-feed__event-actions">
                        <Show when={moduleEntity()}>
                          {(module) => (
                            <>
                              <button
                                type="button"
                                class="world-feed__module-locate"
                                data-world-feed-module-locate={module().id}
                                aria-label={`${tr(locale(), "定位模块", "Locate module")} ${readableModuleLabel(module(), locale())}`}
                                onClick={() => props.onFocusModule?.(event)}
                              >
                                {tr(locale(), "定位模块", "Locate module")}: {readableModuleLabel(module(), locale())}
                              </button>
                              <Show when={typeof props.onPanStageToEntity === "function"}>
                                <button
                                  type="button"
                                  class="world-feed__module-locate world-feed__pan-stage"
                                  data-world-feed-pan-stage={`module_visual:${module().id}`}
                                  onClick={() => props.onPanStageToEntity({ kind: "module_visual", id: module().id })}
                                >
                                  {tr(locale(), "⊕ 视野居中", "⊕ Center View")}
                                </button>
                              </Show>
                            </>
                          )}
                        </Show>
                        <Show when={anchorTarget()}>
                          {(anchor) => (
                            <>
                              <button
                                type="button"
                                class="world-feed__module-locate world-feed__entity-locate"
                                data-world-feed-entity-locate={`${anchor().kind}:${anchor().id}`}
                                aria-label={`${tr(locale(), "定位目标", "Locate target")} ${anchor().label}`}
                                onClick={() => props.onFocusAnchorEntity?.(event)}
                              >
                                {tr(locale(), "定位目标", "Locate target")}: {anchor().label}
                              </button>
                              <Show when={typeof props.onPanStageToEntity === "function"}>
                                <button
                                  type="button"
                                  class="world-feed__module-locate world-feed__pan-stage"
                                  data-world-feed-pan-stage={`${anchor().kind}:${anchor().id}`}
                                  onClick={() => props.onPanStageToEntity({ kind: anchor().kind, id: anchor().id })}
                                >
                                  {tr(locale(), "⊕ 视野居中", "⊕ Center View")}
                                </button>
                              </Show>
                            </>
                          )}
                        </Show>
                      </div>
                    </article>
                  );
                }}
              </For>
            </Show>
          </div>
        </Show>
        <Show when={(Array.isArray(feed().sector_supply_index) && feed().sector_supply_index.length > 0) || (Array.isArray(feed().corridor_depot_plaques) && feed().corridor_depot_plaques.length > 0)}>
          <div class="badge-row world-feed__sector-pulse" data-testid="world-feed-sector-pulse">
            <For each={Array.isArray(feed().sector_supply_index) ? feed().sector_supply_index : []}>
              {(entry) => (
                <span class={`badge ${entry.has_active_storm_emergency ? "badge--warn" : "badge--accent"}`}>
                  {`${entry.region_id} · ${entry.material_kind} (${entry.open_supply_qty ?? 0}/${entry.open_demand_qty ?? 0})`}
                </span>
              )}
            </For>
            <For each={Array.isArray(feed().corridor_depot_plaques) ? feed().corridor_depot_plaques : []}>
              {(plaque) => (
                <span class="badge badge--good">
                  {tr(
                    locale(),
                    `走廊铭牌 ${plaque.region_or_corridor_label} T${plaque.milestone_tier}`,
                    `Plaque ${plaque.region_or_corridor_label} T${plaque.milestone_tier}`,
                  )}
                </span>
              )}
            </For>
          </div>
        </Show>
        <AsyncReliefEchoList echoes={typeof props.reliefEchoes === "function" ? props.reliefEchoes() : props.reliefEchoes} locale={locale()} onPanToSite={(siteId) => props.onPanStageToEntity?.({ kind: "location", id: siteId })} />
      </div>
    </details>
  );
}

export { WorldFeedPanel };
