import { createEffect, createSignal, For, Show } from "solid-js";
import { compareUnsignedDecimal } from "./world_feed_state.js";
import { pixelWorldMajorEventPresentation } from "./pixel_world_presentation.js";
import { pixelWorldReadableModuleLabel } from "./pixel_world_identity.js";
import {
  formatChineseMaterialLabel,
  formatEnglishMaterialLabel,
} from "./pixel_world_bilingual_labels.js";
import { AsyncReliefEchoList } from "./cliffhanger_relief_surface.jsx";

function readFeed(props) {
  return typeof props.feed === "function" ? props.feed() : props.feed || {};
}

function isZhLocale(locale) {
  return String(locale || "").trim().toLowerCase().startsWith("zh");
}

function readableModuleLabel(module, locale) {
  return pixelWorldReadableModuleLabel(
    module,
    module?.id,
    isZhLocale(locale),
  );
}

const REGION_LABELS = {
  east_ridge: ["东脊扇区", "East Ridge"],
  north_basin: ["北极盆地", "North Basin"],
  south_ridge: ["南麓走廊", "South Ridge"],
  west_glacier: ["西环冰盖", "West Glacier"],
  central_basin: ["中央盆地", "Central Basin"],
  rift_valley: ["裂谷矿带", "Rift Valley"],
};

function formatSectorRegionLabel(regionId, locale) {
  const raw = String(regionId || "").trim();
  if (!raw) return isZhLocale(locale) ? "扇区" : "Sector";
  const pair = REGION_LABELS[raw.toLowerCase()];
  if (pair) return isZhLocale(locale) ? pair[0] : pair[1];
  return raw
    .replace(/[-_]+/g, " ")
    .replace(/\b\w/g, (ch) => ch.toUpperCase());
}

function formatSectorSupplyChip(entry, locale) {
  const zh = isZhLocale(locale);
  const region = formatSectorRegionLabel(entry?.region_id, locale);
  const material = zh
    ? formatChineseMaterialLabel(entry?.material_kind)
    : formatEnglishMaterialLabel(entry?.material_kind);
  const sup = entry?.open_supply_qty ?? 0;
  const dem = entry?.open_demand_qty ?? 0;
  const prefix = entry?.has_active_storm_emergency ? "⚠ " : "";
  return zh
    ? `${prefix}${region} · ${material} 供${sup}/需${dem}`
    : `${prefix}${region} · ${material} S${sup}/D${dem}`;
}

function statusCopy(locale, translate, status) {
  const copy = {
    loading: ["正在加载世界动态…", "Loading world activity…"],
    ready: ["实时环境流", "Ambient live stream"],
    empty: ["暂无世界动态", "No world activity yet"],
    replay: ["回放上下文", "Replay context"],
    gap: ["世界动态已过期", "World activity is stale"],
    unavailable: ["世界动态不可用", "World activity unavailable"],
  }[status] || ["世界动态不可用", "World activity unavailable"];
  return translate(locale, copy[0], copy[1]);
}

function statusBadgeLabel(locale, translate, status) {
  const copy = {
    loading: ["同步中", "SYNCING"],
    ready: ["实时", "LIVE"],
    empty: ["暂无动态", "NO EVENTS"],
    replay: ["回放", "REPLAY"],
    gap: ["断档", "GAP"],
    unavailable: ["不可用", "UNAVAILABLE"],
  }[status] || ["不可用", "UNAVAILABLE"];
  return translate(locale, copy[0], copy[1]);
}

function statusBadgeClass(status) {
  const stateClass = `world-feed__status-badge world-feed__status-badge--${status || "unknown"}`;
  if (status === "ready" || status === "replay") return `badge badge--accent ${stateClass}`;
  if (status === "gap" || status === "unavailable") return `badge badge--warn ${stateClass}`;
  return `badge ${stateClass}`;
}

const GAP_REASON_ZH = {
  cursor_gap: "事件游标断档",
  reorg_epoch_changed: "世界纪元切换",
  cursor_invalid: "游标校验失效",
};

const UNAVAILABLE_REASON_ZH = {
  source_unavailable: "数据源暂不可达",
  permission_denied: "访问权限不足",
  schema_unsupported: "协议版本不支持",
};

function reasonCopy(locale, translate, feed) {
  if (feed.status === "gap") {
    if (feed.gapReason === "event_identity_conflict") {
      return translate(
        locale,
        "运行时发现同一世界事件身份对应互相冲突的载荷。已清除动态，必须重新加载权威快照。",
        "The runtime found conflicting payloads for the same world-event identity. The feed was cleared; reload the authoritative snapshot.",
      );
    }
    const rawKey = String(feed.gapReason || "cursor_invalid").trim().toLowerCase();
    const reasonEn = rawKey.replace(/_/g, " ");
    const reasonZh = GAP_REASON_ZH[rawKey] || reasonEn;
    return translate(
      locale,
      `游标或历史分叉不连续（${reasonZh}）。已停止追加，必须重新加载权威快照。`,
      `The cursor or history is discontinuous (${reasonEn}). Appending stopped; reload the authoritative snapshot.`,
    );
  }
  if (feed.status === "unavailable") {
    const rawKey = String(feed.unavailableReason || "source_unavailable").trim().toLowerCase();
    const reasonEn = rawKey.replace(/_/g, " ");
    const reasonZh = UNAVAILABLE_REASON_ZH[rawKey] || reasonEn;
    return translate(
      locale,
      `运行时暂未提供可验证的世界动态（${reasonZh}）。`,
      `The runtime did not provide a verifiable World Feed (${reasonEn}).`,
    );
  }
  if (feed.status === "replay") {
    return translate(locale, "这是游标回放上下文，不代表玩家动作成功。", "This is cursor replay context; it does not prove a player action succeeded.");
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

function eventKindLabel(event, locale, translate) {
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
  if (known) return translate(locale, known[0], known[1]);
  if (!snakeKey) return translate(locale, "世界更新", "World update");
  const enFallback = snakeKey
    .replace(/_/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
  return translate(locale, "世界更新", enFallback);
}

function isCrisisFeedEvent(event) {
  const snakeKey = normalizeEventKindKey(event?.kind);
  return Boolean(
    event?.major_event?.category === "crisis"
      || snakeKey.includes("crisis")
      || (Number(event?.major_event?.severity) || 0) >= 4,
  );
}

function isCoalescableAmbientEvent(event) {
  if (!event || isCrisisFeedEvent(event)) return false;
  if (event.major_event || event.receipt_ref != null) return false;
  if (event.module_visual_entity_id || event.entity_id) return false;
  return true;
}

function coalesceConsecutiveAmbientEvents(events, expandRepeats = false) {
  const metaMap = new WeakMap();
  if (expandRepeats || events.length < 2) {
    return { items: events, metaMap, collapsedExtra: 0 };
  }
  const groups = [];
  let collapsedExtra = 0;
  for (const event of events) {
    const prev = groups.at(-1);
    if (
      prev
      && isCoalescableAmbientEvent(prev.event)
      && isCoalescableAmbientEvent(event)
      && normalizeEventKindKey(prev.event.kind) === normalizeEventKindKey(event.kind)
      && String(prev.event.summary || "").trim() === String(event.summary || "").trim()
    ) {
      prev.event = event;
      prev.repeatCount += 1;
      collapsedExtra += 1;
    } else {
      groups.push({ event, repeatCount: 1, firstSeq: event?.event_seq });
    }
  }
  const items = [];
  for (const g of groups) {
    items.push(g.event);
    if (g.event && typeof g.event === "object") {
      metaMap.set(g.event, { repeatCount: g.repeatCount, firstSeq: g.firstSeq });
    }
  }
  return { items, metaMap, collapsedExtra };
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
  const [newestFirst, setNewestFirst] = createSignal(false);
  const [expandRepeats, setExpandRepeats] = createSignal(false);
  let eventsContainerRef = null;
  let lastWorldId;

  const locale = () => (typeof props.locale === "function" ? props.locale() : props.locale || "en");
  const translate = (localeValue, zh, en) => (typeof props.tr === "function" ? props.tr(localeValue, zh, en) : en);
  const feed = () => readFeed(props);

  createEffect(() => {
    const nextWorldId = feed().worldId ?? null;
    if (lastWorldId !== undefined && nextWorldId !== lastWorldId) {
      setCategoryFilter("all");
      setNewestFirst(false);
      setExpandRepeats(false);
    }
    lastWorldId = nextWorldId;
  });

  const presentationEvents = () => [...(feed().events || [])].sort(
    (left, right) => compareUnsignedDecimal(left?.event_seq, right?.event_seq),
  );
  const crisisEvents = () => presentationEvents().filter((event) => isCrisisFeedEvent(event));
  const opsEvents = () => presentationEvents().filter((event) => !isCrisisFeedEvent(event));
  const filteredEvents = () => {
    const activeFilter = categoryFilter();
    if (activeFilter === "crisis") return crisisEvents();
    if (activeFilter === "ops") return opsEvents();
    return presentationEvents();
  };
  const coalescedModel = () => coalesceConsecutiveAmbientEvents(filteredEvents(), expandRepeats());
  const visibleEvents = () => {
    const items = coalescedModel().items;
    return newestFirst() ? [...items].reverse() : items;
  };
  const sectorPulseList = () => {
    const propVal = typeof props.sectorSupplyIndex === "function" ? props.sectorSupplyIndex() : props.sectorSupplyIndex;
    if (Array.isArray(propVal) && propVal.length > 0) return propVal;
    return Array.isArray(feed().sector_supply_index) ? feed().sector_supply_index : [];
  };
  const corridorPlaquesList = () => {
    const propVal = typeof props.corridorDepotPlaques === "function" ? props.corridorDepotPlaques() : props.corridorDepotPlaques;
    if (Array.isArray(propVal) && propVal.length > 0) return propVal;
    return Array.isArray(feed().corridor_depot_plaques) ? feed().corridor_depot_plaques : [];
  };
  const status = () => String(feed().status || "unavailable");
  const statusLabel = () => statusCopy(locale(), translate, status());
  const summaryStatusLabel = () => statusBadgeLabel(locale(), translate, status());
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
      onToggle={(ev) => {
        if (ev.currentTarget.open && !newestFirst() && eventsContainerRef) {
          queueMicrotask(() => {
            if (eventsContainerRef) eventsContainerRef.scrollTop = eventsContainerRef.scrollHeight;
          });
        }
      }}
    >
      <summary
        class="panel__header panel__header--stack world-feed__summary"
        data-world-feed-latest={latestEvent()?.event_seq == null ? undefined : String(latestEvent().event_seq)}
      >
        <div class="panel__eyebrow">{translate(locale(), "环境上下文", "Ambient Context")}</div>
        <div class="world-feed__summary-line">
          <div class="panel__title">{translate(locale(), "世界动态", "World Feed")}</div>
          <div class="world-feed__summary-badges">
            <Show when={presentationEvents().length > 0}>
              <span class="badge world-feed__count-badge" data-testid="world-feed-event-count">
                {translate(
                  locale(),
                  `${presentationEvents().length} 条动态`,
                  `${presentationEvents().length} ${presentationEvents().length === 1 ? "event" : "events"}`,
                )}
              </span>
            </Show>
            <span
              class={statusBadgeClass(status())}
              data-world-feed-summary-status={status()}
              aria-live="polite"
              aria-atomic="true"
            >
              {summaryStatusLabel()}
            </span>
          </div>
        </div>
        <div class="panel__meta-copy">
          {translate(locale(), "只读的运行时环境投影；不会替代行动回执，也不会证明玩家动作成功。", "Read-only runtime context; it never replaces Action Receipt or proves a player action succeeded.")}
        </div>
        <Show
          when={latestEvent()}
          fallback={(
            <div class="world-feed__latest world-feed__latest--empty" data-world-feed-latest-empty="true">
              {status() === "loading"
                ? translate(locale(), "等待最新环境动态。", "Waiting for the latest ambient activity.")
                : status() === "unavailable"
                  ? translate(locale(), "最新环境动态不可用。", "The latest ambient activity is unavailable.")
                  : translate(locale(), "暂无最新环境动态。", "No latest ambient activity is available.")}
            </div>
          )}
        >
          <div class="world-feed__latest" data-world-feed-latest="true">
            <span class="world-feed__latest-copy">{`${translate(locale(), "最新", "Latest")}: ${latestEvent().summary} · ${eventKindLabel(latestEvent(), locale(), translate)}`}</span>
          </div>
        </Show>
      </summary>
      <div class="panel__body world-feed__body">
        <div class="world-feed__status-row">
          <span class={statusBadgeClass(status())}>{statusLabel()}</span>
          <Show when={feed().worldId}>
            <span class="badge">{translate(locale(), `世界 ${feed().worldId}`, `world=${feed().worldId}`)}</span>
          </Show>
          <Show when={feed().reorgEpoch != null}>
            <span class="badge">{translate(locale(), `纪元 ${feed().reorgEpoch}`, `epoch=${feed().reorgEpoch}`)}</span>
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
            {translate(locale(), "收起", "Collapse")}
          </button>
        </div>
        <Show when={reasonCopy(locale(), translate, feed())}>
          <div
            class="feedback-detail world-feed__notice"
            role={status() === "gap" || status() === "unavailable" ? "alert" : "status"}
            aria-live={status() === "gap" || status() === "unavailable" ? "assertive" : "polite"}
            aria-atomic="true"
          >
            {reasonCopy(locale(), translate, feed())}
          </div>
        </Show>
        <Show when={shouldReload()}>
          <div class="toolbar world-feed__recovery">
            <button
              type="button"
              data-world-feed-action="reload-authoritative-snapshot"
              onClick={() => props.onReloadSnapshot?.()}
            >
              {translate(locale(), "重新加载权威快照", "Reload authoritative snapshot")}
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
              {translate(locale(), "重试世界动态", "Retry World Feed")}
            </button>
          </div>
        </Show>
        <Show when={presentationEvents().length >= 2 || categoryFilter() !== "all"}>
          <div
            class="world-feed__filters"
            role="group"
            aria-label={translate(locale(), "世界动态分类筛选", "Filter world feed events")}
          >
            <button
              type="button"
              class="world-feed__filter-pill"
              data-world-feed-filter="all"
              aria-pressed={categoryFilter() === "all" ? "true" : "false"}
              onClick={() => setCategoryFilter("all")}
            >
              {translate(locale(), `全部 (${presentationEvents().length})`, `All (${presentationEvents().length})`)}
            </button>
            <button
              type="button"
              class="world-feed__filter-pill world-feed__filter-pill--crisis"
              data-world-feed-filter="crisis"
              aria-pressed={categoryFilter() === "crisis" ? "true" : "false"}
              onClick={() => setCategoryFilter("crisis")}
            >
              {translate(locale(), `危机告警 (${crisisEvents().length})`, `Alerts (${crisisEvents().length})`)}
            </button>
            <button
              type="button"
              class="world-feed__filter-pill"
              data-world-feed-filter="ops"
              aria-pressed={categoryFilter() === "ops" ? "true" : "false"}
              onClick={() => setCategoryFilter("ops")}
            >
              {translate(locale(), `产线与行动 (${opsEvents().length})`, `Ops & Agents (${opsEvents().length})`)}
            </button>
            <Show when={coalescedModel().collapsedExtra > 0 || expandRepeats()}>
              <button
                type="button"
                class="world-feed__filter-pill"
                data-testid="world-feed-repeats-toggle"
                aria-pressed={expandRepeats() ? "true" : "false"}
                onClick={() => setExpandRepeats((v) => !v)}
              >
                {expandRepeats()
                  ? translate(locale(), "合并重复", "Fold repeats")
                  : translate(locale(), `展开合并 (+${coalescedModel().collapsedExtra})`, `Expand (+${coalescedModel().collapsedExtra})`)}
              </button>
            </Show>
            <button
              type="button"
              class="world-feed__filter-pill world-feed__order-pill"
              data-testid="world-feed-order-toggle"
              aria-pressed={newestFirst() ? "true" : "false"}
              onClick={() => setNewestFirst((v) => !v)}
            >
              {newestFirst()
                ? translate(locale(), "⇅ 最新置顶", "⇅ Newest")
                : translate(locale(), "⇅ 时间顺序", "⇅ Oldest")}
            </button>
          </div>
        </Show>
        <Show
          when={presentationEvents().length > 0}
          fallback={
            <Show when={status() !== "unavailable"}>
              <div class="world-feed__empty" data-world-feed-empty="true">
                {status() === "loading"
                  ? translate(locale(), "正在等待世界动态流响应…", "Waiting for the world activity stream…")
                  : status() === "empty"
                    ? translate(
                      locale(),
                      "权威运行时尚未发布世界更新中的事件。此动态仅作上下文；请继续当前玩家目标，下一次权威世界更新后动态会刷新。",
                      "No authoritative world update has published events yet. This feed is context only—continue your Player goal; the feed will update after the next authoritative world update.",
                    )
                    : translate(locale(), "没有可显示的环境事件。", "No ambient events are available to display.")}
              </div>
            </Show>
          }
        >
          <div
            ref={(el) => { eventsContainerRef = el; }}
            class="event-list world-feed__events"
            data-world-feed-events="true"
          >
            <Show
              when={visibleEvents().length > 0}
              fallback={(
                <div class="world-feed__empty" data-world-feed-filter-empty="true">
                  <span>{translate(locale(), "该分类下暂无世界动态。", "No world activity in this category.")}</span>
                  <Show when={categoryFilter() !== "all"}>
                    {" "}
                    <button
                      type="button"
                      class="world-feed__filter-pill"
                      data-testid="world-feed-filter-reset"
                      onClick={() => setCategoryFilter("all")}
                    >
                      {translate(locale(), "显示全部动态", "Show all activity")}
                    </button>
                  </Show>
                </div>
              )}
            >
              <For each={visibleEvents()}>
                {(rawEvent) => {
                  const event = () => rawEvent;
                  const repeatMeta = () => coalescedModel().metaMap.get(rawEvent) || { repeatCount: 1, firstSeq: rawEvent?.event_seq };
                  const tickVal = () => eventLogicalTick(event());
                  const moduleEntity = () => props.resolveModuleVisualEntity?.(event()) || null;
                  const anchorTarget = () => (moduleEntity() ? null : (props.resolveAnchorEntity?.(event()) || null));
                  const hasActions = () => Boolean(moduleEntity() || anchorTarget());
                  return (
                    <article
                      class={`event-card world-feed__event${event().major_event ? ` world-feed__event--major ${pixelWorldMajorEventPresentation(event().major_event, locale()).shape.split(" ").map((token) => `world-feed__event--${token}`).join(" ")}` : ""}`}
                      data-world-feed-event={event().event_seq}
                      data-world-feed-major-event={event().major_event ? event().event_seq : undefined}
                      data-major-event-category={event().major_event?.category}
                      data-major-event-lifecycle={event().major_event?.lifecycle}
                      data-major-event-severity={event().major_event?.severity}
                    >
                      <div class="event-card__header world-feed__event-header">
                        <div class="event-card__title">{event().summary}</div>
                        <div class="world-feed__event-badges">
                          <Show when={repeatMeta().repeatCount > 1}>
                            <span class="badge badge--diagnostic" data-testid="world-feed-coalesced-badge">
                              {`×${repeatMeta().repeatCount} (#${repeatMeta().firstSeq}–#${event().event_seq})`}
                            </span>
                          </Show>
                          <Show when={tickVal() !== null}>
                            <span class="badge badge--accent world-feed__tick-badge" data-world-feed-event-tick={String(tickVal())}>
                              {translate(locale(), `世界 Tick ${tickVal()}`, `tick=${tickVal()}`)}
                            </span>
                          </Show>
                          <span class="badge">{`#${event().event_seq}`}</span>
                        </div>
                      </div>
                      <div class="event-card__meta world-feed__event-meta">
                        <span>{eventKindLabel(event(), locale(), translate)}</span>
                        <Show when={event().receipt_ref != null}>
                          <a
                            data-world-feed-receipt-ref={event().receipt_ref}
                            class="world-feed__receipt-link"
                            href="#viewer-action-receipt"
                          >
                            {translate(locale(), `回执 ${event().receipt_ref} →`, `View explicit receipt ${event().receipt_ref}`)}
                          </a>
                        </Show>
                      </div>
                      <Show when={event().major_event}>
                        <div
                          class="feedback-detail world-feed__major-event-status"
                          data-major-event-status={pixelWorldMajorEventPresentation(event().major_event, locale()).shape}
                          role={event().major_event.freshness === "current" && status() === "ready" ? "status" : undefined}
                          aria-live={event().major_event.freshness === "current" && status() === "ready" ? "polite" : undefined}
                        >
                          {majorEventStatusCopy(event(), locale())}
                        </div>
                      </Show>
                      <Show when={hasActions()}>
                        <div class="world-feed__event-actions">
                          <Show when={moduleEntity()}>
                            {(module) => (
                              <>
                                <button
                                  type="button"
                                  class="world-feed__module-locate"
                                  data-world-feed-module-locate={module().id}
                                  aria-label={`${translate(locale(), "定位模块", "Locate module")} ${readableModuleLabel(module(), locale())}`}
                                  onClick={() => props.onFocusModule?.(event())}
                                >
                                  {translate(locale(), "定位模块", "Locate module")}: {readableModuleLabel(module(), locale())}
                                </button>
                                <Show when={typeof props.onPanStageToEntity === "function"}>
                                  <button
                                    type="button"
                                    class="world-feed__module-locate world-feed__pan-stage"
                                    data-world-feed-pan-stage={`module_visual:${module().id}`}
                                    onClick={() => props.onPanStageToEntity({ kind: "module_visual", id: module().id })}
                                  >
                                    {translate(locale(), "⊕ 视野居中", "⊕ Center View")}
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
                                  aria-label={`${translate(locale(), "定位目标", "Locate target")} ${anchor().label}`}
                                  onClick={() => props.onFocusAnchorEntity?.(event())}
                                >
                                  {translate(locale(), "定位目标", "Locate target")}: {anchor().label}
                                </button>
                                <Show when={typeof props.onPanStageToEntity === "function"}>
                                  <button
                                    type="button"
                                    class="world-feed__module-locate world-feed__pan-stage"
                                    data-world-feed-pan-stage={`${anchor().kind}:${anchor().id}`}
                                    onClick={() => props.onPanStageToEntity({ kind: anchor().kind, id: anchor().id })}
                                  >
                                    {translate(locale(), "⊕ 视野居中", "⊕ Center View")}
                                  </button>
                                </Show>
                              </>
                            )}
                          </Show>
                        </div>
                      </Show>
                    </article>
                  );
                }}
              </For>
            </Show>
          </div>
        </Show>
        <Show when={sectorPulseList().length > 0 || corridorPlaquesList().length > 0}>
          <div class="badge-row world-feed__sector-pulse" data-testid="world-feed-sector-pulse">
            <For each={sectorPulseList()}>
              {(entry) => (
                <span class={`badge ${entry.has_active_storm_emergency ? "badge--warn" : "badge--accent"}`}>
                  {formatSectorSupplyChip(entry, locale())}
                </span>
              )}
            </For>
            <For each={corridorPlaquesList()}>
              {(plaque) => (
                <span class="badge badge--good">
                  {translate(
                    locale(),
                    `★ 走廊铭牌 ${plaque.region_or_corridor_label} T${plaque.milestone_tier}`,
                    `★ Plaque ${plaque.region_or_corridor_label} T${plaque.milestone_tier}`,
                  )}
                </span>
              )}
            </For>
          </div>
        </Show>
        <AsyncReliefEchoList
          echoes={typeof props.reliefEchoes === "function" ? props.reliefEchoes() : props.reliefEchoes}
          locale={locale()}
          resolveSiteLabel={props.resolveSiteLabel}
          onPanToSite={(siteId) => props.onPanStageToEntity?.({ kind: "location", id: siteId })}
        />
      </div>
    </details>
  );
}

export { WorldFeedPanel };
