import { fireEvent, render, screen } from "@solidjs/testing-library";
import { describe, expect, it, vi } from "vitest";
import { WorldFeedPanel } from "./world_feed_panel.jsx";

const tr = (_locale, zh, en) => en;

const majorEvent = (overrides = {}) => ({
  schema_version: "major_world_event/v1",
  identity: { world_id: "world-a", reorg_epoch: 2, event_seq: 7 },
  category: "crisis",
  severity: 4,
  lifecycle: "active",
  source: { authority: "runtime_journal", event_kind: "crisis_spawned" },
  freshness: "current",
  visibility: "public",
  logical_time: 42,
  causal_reference: { type: "action", data: 44 },
  world_anchor: null,
  ...overrides,
});

describe("WorldFeedPanel", () => {
  it("keeps an explicit contextual surface for every protocol state", () => {
    const onReloadSnapshot = vi.fn();
    const onRetryFeed = vi.fn();
    const { container } = render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "gap",
          events: [],
          worldId: "world-a",
          reorgEpoch: 4,
          gapReason: "reorg_epoch_changed",
          snapshotReloadRequired: true,
          stale: true,
        })}
        locale={() => "en"}
        tr={tr}
        onReloadSnapshot={onReloadSnapshot}
        onRetryFeed={onRetryFeed}
      />
    ));
    expect(container.querySelector("#viewer-world-feed")).toBeTruthy();
    expect(container.querySelector('[data-world-feed-summary-status="gap"]')).toHaveTextContent("GAP");
    expect(screen.getByText("GAP", { selector: '[data-world-feed-summary-status]' })).toBeInTheDocument();
    const reloadButton = screen.getByRole("button", { name: /reload authoritative snapshot/i });
    expect(reloadButton).toBeInTheDocument();
    fireEvent.click(reloadButton);
    expect(onReloadSnapshot).toHaveBeenCalledTimes(1);
    expect(onRetryFeed).not.toHaveBeenCalled();
  });

  it("offers a distinct World Feed retry for an unavailable source without snapshot recovery", () => {
    const onReloadSnapshot = vi.fn();
    const onRetryFeed = vi.fn();
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "unavailable",
          events: [],
          worldId: "world-a",
          reorgEpoch: "0",
          unavailableReason: "source_unavailable",
          snapshotReloadRequired: false,
          stale: true,
        })}
        locale={() => "en"}
        tr={tr}
        onReloadSnapshot={onReloadSnapshot}
        onRetryFeed={onRetryFeed}
      />
    ));
    expect(screen.getByText("UNAVAILABLE", { selector: '[data-world-feed-summary-status]' })).toBeInTheDocument();
    const retryButton = screen.getByRole("button", { name: /retry world feed/i });
    expect(retryButton).toBeInTheDocument();
    fireEvent.click(retryButton);
    expect(onRetryFeed).toHaveBeenCalledTimes(1);
    expect(onReloadSnapshot).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: /reload authoritative snapshot/i })).not.toBeInTheDocument();
  });

  it("explains identity conflicts and offers authoritative snapshot recovery", () => {
    const onReloadSnapshot = vi.fn();
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "gap",
          events: [],
          worldId: "world-a",
          reorgEpoch: 2,
          gapReason: "event_identity_conflict",
          snapshotReloadRequired: true,
          stale: true,
        })}
        locale={() => "en"}
        tr={tr}
        onReloadSnapshot={onReloadSnapshot}
      />
    ));

    expect(screen.getByText(
      "The runtime found conflicting payloads for the same world-event identity. The feed was cleared; reload the authoritative snapshot.",
    )).toBeInTheDocument();
    const reloadButton = screen.getByRole("button", { name: /reload authoritative snapshot/i });
    fireEvent.click(reloadButton);
    expect(onReloadSnapshot).toHaveBeenCalledTimes(1);
  });

  it("explains why an empty feed is expected and names the next authoritative signal", () => {
    render(() => (
      <WorldFeedPanel
        feed={() => ({ status: "empty", events: [] })}
        locale={() => "en"}
        tr={tr}
      />
    ));

    expect(screen.getByText("NO EVENTS", { selector: '[data-world-feed-summary-status]' })).toBeInTheDocument();
    expect(screen.getByText(
      "No authoritative world update has published events yet. This feed is context only—continue your Player goal; the feed will update after the next authoritative world update.",
    )).toBeInTheDocument();
  });

  it("renders events as ambient context and links only explicit receipt refs", () => {
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [
            { event_seq: 7, kind: "resource_change", summary: "Ore changed", detail: "ore +1", receipt_ref: null },
            { event_seq: 8, kind: "agent_spoke", summary: "Agent spoke", detail: "hello", receipt_ref: "receipt-8" },
          ],
          worldId: "world-a",
          reorgEpoch: 1,
          stale: false,
        })}
        locale={() => "en"}
        tr={tr}
        onReloadSnapshot={() => {}}
      />
    ));
    expect(screen.getByText("World Feed")).toBeInTheDocument();
    expect(screen.getByText("Ore changed")).toBeInTheDocument();
    expect(screen.getByText("Agent spoke")).toBeInTheDocument();
    expect(document.querySelectorAll("a[data-world-feed-receipt-ref]")).toHaveLength(1);
  });

  it("offers module locate only for a live snapshot target", () => {
    const onFocusModule = vi.fn();
    const liveModule = { id: "module-relay", label: "Relay Seven" };
    const resolveModuleVisualEntity = (event) => event.module_visual_entity_id === liveModule.id ? liveModule : null;
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [
            { event_seq: 100, kind: "ModuleVisualEntityRemoved", summary: "Removed marker reference", module_visual_entity_id: "module-deleted" },
            { event_seq: 101, kind: "ModuleVisualEntityUpserted", summary: "Relay marker published", module_visual_entity_id: "module-relay" },
          ],
        })}
        locale={() => "en"}
        tr={tr}
        resolveModuleVisualEntity={resolveModuleVisualEntity}
        onFocusModule={onFocusModule}
      />
    ));
    expect(document.querySelectorAll("[data-world-feed-module-locate]")).toHaveLength(1);
    const locate = screen.getByRole("button", { name: /locate module relay seven/i });
    fireEvent.click(locate);
    expect(onFocusModule).toHaveBeenCalledWith(expect.objectContaining({ module_visual_entity_id: "module-relay" }));
    expect(screen.queryByRole("button", { name: /locate module module-deleted/i })).not.toBeInTheDocument();
  });

  it.each([null, "", "module-relay"])("uses the localized readable module fallback for a %s label", (label) => {
    const module = { id: "module-relay", kind: "relay", label };
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [{ event_seq: 101, kind: "module_visual_entity_upserted", summary: "Relay marker published", module_visual_entity_id: module.id }],
        })}
        locale={() => "zh"}
        tr={(_locale, zh) => zh}
        resolveModuleVisualEntity={() => module}
      />
    ));

    const locate = screen.getByRole("button", { name: "定位模块 模块 relay:module-relay" });
    expect(locate).toHaveTextContent("定位模块: 模块 relay:module-relay");
  });

  it("surfaces the highest event sequence in the collapsed summary while preserving feed status", () => {
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [
            { event_seq: 7, kind: "resource_change", summary: "Ore changed", detail: "ore +1", receipt_ref: null },
            { event_seq: 8, kind: "weather_shift", summary: "Solar flare reached the belt", detail: "ambient", receipt_ref: null },
          ],
        })}
        locale={() => "en"}
        tr={tr}
      />
    ));

    const summary = document.querySelector(".world-feed__summary");
    expect(summary).toHaveAttribute("data-world-feed-latest", "8");
    expect(summary).toHaveTextContent("LIVE");
    expect(summary).toHaveTextContent("Latest: Solar flare reached the belt");
  });

  it("formats runtime kinds and keeps diagnostic JSON out of the player feed", () => {
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [{
            event_seq: 9,
            kind: "snapshot_created",
            summary: "World snapshot updated",
            detail: '{"kind":"SnapshotCreated","internal_state":"raw"}',
            receipt_ref: null,
          }],
        })}
        locale={() => "en"}
        tr={tr}
      />
    ));

    expect(screen.getByText("World snapshot")).toBeInTheDocument();
    expect(screen.queryByText("snapshot_created")).not.toBeInTheDocument();
    expect(document.body).not.toHaveTextContent("internal_state");
  });

  it("presents World Feed events in ascending event sequence order", () => {
    const { container } = render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [
            { event_seq: 7, kind: "resource_change", summary: "Older event", detail: "ore +1", receipt_ref: null },
            { event_seq: 8, kind: "agent_spoke", summary: "Newer event", detail: "hello", receipt_ref: null },
          ],
        })}
        locale={() => "en"}
        tr={tr}
      />
    ));
    expect(Array.from(container.querySelectorAll("[data-world-feed-event]"), (event) => event.getAttribute("data-world-feed-event"))).toEqual([
      "7",
      "8",
    ]);
  });

  it("sorts exact decimal u64 sequences without Number precision loss", () => {
    const { container } = render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [
            { event_seq: "9007199254740993", kind: "newer", summary: "Newer exact event", detail: "", receipt_ref: null },
            { event_seq: "9007199254740992", kind: "older", summary: "Older exact event", detail: "", receipt_ref: null },
          ],
        })}
        locale={() => "en"}
        tr={tr}
      />
    ));

    expect(Array.from(container.querySelectorAll("[data-world-feed-event]"), (event) => event.getAttribute("data-world-feed-event"))).toEqual([
      "9007199254740992",
      "9007199254740993",
    ]);
  });

  it("renders an anchored-less current crisis as ambient context, never as a stage marker or formal receipt", () => {
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [{
            event_seq: 7,
            kind: "major_world_event",
            summary: "A crisis is active",
            detail: "Ambient crisis context",
            receipt_ref: null,
            major_event: majorEvent(),
          }],
          worldId: "world-a",
          reorgEpoch: 2,
          stale: false,
        })}
        locale={() => "en"}
        tr={tr}
      />
    ));

    const event = document.querySelector('[data-world-feed-major-event="7"]');
    expect(event).toBeInTheDocument();
    expect(event).toHaveAttribute("data-major-event-category", "crisis");
    expect(event).toHaveAttribute("data-major-event-lifecycle", "active");
    expect(event).toHaveAttribute("data-major-event-severity", "4");
    expect(event).toHaveClass("world-feed__event--severity-4");
    expect(event).toHaveClass("world-feed__event--lifecycle-active");
    expect(event).toHaveTextContent("Crisis active · severity 4");
    expect(event.querySelector("[data-major-event-stage-marker]")).toBeNull();
    expect(event.querySelector("[data-major-event-highlight]")).toBeNull();
    expect(event.querySelector("[data-world-feed-receipt-ref]")).toBeNull();
    expect(document.querySelectorAll("#viewer-action-receipt")).toHaveLength(0);
  });

  it("keeps replayed historical crisis context in the feed without a toast or attention announcement", () => {
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "replay",
          events: [{
            event_seq: 7,
            kind: "major_world_event",
            summary: "Historical crisis",
            detail: "Replay context",
            receipt_ref: null,
            major_event: majorEvent({ freshness: "last_known" }),
          }],
          worldId: "world-a",
          reorgEpoch: 2,
          stale: false,
        })}
        locale={() => "en"}
        tr={tr}
      />
    ));

    expect(document.querySelector('[data-world-feed-major-event="7"]')).toBeInTheDocument();
    expect(document.querySelector('[data-world-feed-major-event-toast="7"]')).toBeNull();
    expect(document.querySelector('[data-world-feed-major-event="7"] [role="status"]')).toBeNull();
    expect(document.querySelector('[data-world-feed-major-event="7"]')).toHaveTextContent("Crisis active · severity 4");
  });

  it("provides a CJK-readable polite status for current crisis context without leaking raw protocol enums", () => {
    const chineseTr = (_locale, zh) => zh;
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [{
            event_seq: 7,
            kind: "major_world_event",
            summary: "发生危机",
            detail: "环境上下文",
            receipt_ref: null,
            major_event: majorEvent(),
          }],
        })}
        locale={() => "zh-CN"}
        tr={chineseTr}
      />
    ));

    const status = screen.getByRole("status");
    expect(status).toHaveAttribute("aria-live", "polite");
    expect(status).toHaveTextContent(/危机/);
    expect(document.body).toHaveTextContent(/重大世界事件/);
    expect(document.body).not.toHaveTextContent(/crisis_spawned|runtime_journal|public|current/);
  });

  it("does not surface a major event after permission is lost", () => {
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "unavailable",
          unavailableReason: "permission_denied",
          stale: true,
          events: [],
        })}
        locale={() => "en"}
        tr={tr}
      />
    ));

    expect(screen.getByText("UNAVAILABLE", { selector: '[data-world-feed-summary-status]' })).toBeInTheDocument();
    expect(document.querySelector("[data-world-feed-major-event]")).toBeNull();
    expect(document.querySelector("[data-world-feed-major-event-toast]")).toBeNull();
  });

  it("normalizes PascalCase event kinds, surfaces the live event count badge, and collapses via the body control", () => {
    const zhTr = (_locale, zh) => zh;
    render(() => (
      <WorldFeedPanel
        feed={() => ({
          status: "ready",
          events: [
            { event_seq: 100, kind: "ModuleVisualEntityRemoved", summary: "Old relay removed", receipt_ref: null },
            { event_seq: 101, kind: "ModuleVisualEntityUpserted", summary: "Relay marker published", receipt_ref: null },
          ],
        })}
        locale={() => "zh-CN"}
        tr={zhTr}
      />
    ));

    const feedDetails = document.querySelector("#viewer-world-feed");
    expect(screen.getByTestId("world-feed-event-count")).toHaveTextContent("2 条动态");
    expect(feedDetails).toHaveTextContent("模块标记已发布");
    expect(feedDetails).toHaveTextContent("模块标记已移除");
    expect(feedDetails).not.toHaveTextContent("ModuleVisualEntityUpserted");

    feedDetails.open = true;
    fireEvent.click(screen.getByTestId("world-feed-collapse"));
    expect(feedDetails.open).toBe(false);
  });
});
