import { createSignal, For, Show } from "solid-js";
import * as core from "./legacy_core.js";
import { handleAgentChatComposerKeyDown } from "./viewer_interaction_panel.jsx";
import { SafeAlternativePanel } from "./safe_alternative_panel.jsx";
import { pixelWorldReadableAgentLabel } from "./pixel_world_identity.js";
import { pixelWorldBlockerPresentation } from "./pixel_world_presentation.js";

function tr(locale, zh, en) {
  return core.isLocaleZh(locale) ? zh : en;
}

function pixelWorldAgentIdentity(agent, fallbackId = "", isLocaleZh = false) {
  return pixelWorldReadableAgentLabel(agent, fallbackId, isLocaleZh) || "Agent";
}

function chatEntryTitle(entry, locale) {
  if (entry.source === "error") {
    return `${entry.targetAgentId || entry.agentId || "agent"} ${tr(locale, "回复失败", "reply failed")}`;
  }
  if (entry.source === "player") {
    return `${tr(locale, "玩家", "Player")} -> ${entry.targetAgentId || entry.agentId || "agent"}`;
  }
  return `${entry.agentId || "agent"} ${tr(locale, "已发言", "spoke")}`;
}

function chatEntryCardClass(entry) {
  if (entry.source === "error") return "event-card event-card--chat-error";
  if (entry.source === "player") return "event-card event-card--chat-player";
  return "event-card event-card--chat-agent";
}

function chatEntryMeta(entry, locale) {
  if (entry.source === "error") {
    const code = entry.code ? ` · code=${entry.code}` : "";
    return `${entry.speaker || "runtime"}${code} · tick=${Number(entry.tick || 0)}`;
  }
  const speaker = entry.speaker || entry.playerId || tr(locale, "未知发言者", "unknown speaker");
  const location = entry.locationId || tr(locale, "未知地点", "unknown location");
  return `${speaker} · ${location} · tick=${Number(entry.tick || 0)}`;
}

function PixelRawDiagnostics(props) {
  const locale = () => props.locale();
  const [open, setOpen] = createSignal(false);
  const value = () => (typeof props.value === "function" ? props.value() : props.value);
  return (
    <details class="diagnostic" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>{tr(locale(), "原始诊断", "Raw diagnostics")}</summary>
      <Show when={open()}>
        <pre class="json">{JSON.stringify(value(), null, 2)}</pre>
      </Show>
    </details>
  );
}

export function PixelWorldFocusCommandSurface(props) {
  const locale = () => props.locale();
  const [draftRevision, setDraftRevision] = createSignal(0);
  const agentId = () => {
    const id = String(core.selectedAgentId() || "").trim();
    return id && core.isAgentVisibleToCurrentSession(id) ? id : null;
  };
  const agentEntity = () => core.state.snapshot?.model?.agents?.[agentId()] || null;
  const agentName = () => pixelWorldAgentIdentity(agentEntity(), agentId(), core.isLocaleZh(locale()));
  const authSurface = () => core.buildAuthSurfaceModel();
  const chatCapability = () => authSurface().capabilities.agent_chat;
  const binding = () => core.selectedAgentBindingInfo();
  const bindingBadgeLabel = () => {
    const boundId = String(binding()?.playerId || "").trim();
    if (!boundId) return null;
    const currentId = String(core.state.auth?.playerId || "").trim();
    return currentId && boundId === currentId
      ? tr(locale(), "已绑定当前玩家", "Bound to you")
      : tr(locale(), "已绑定玩家", "Bound player");
  };
  const chatFeedback = () => core.snapshotSemanticFeedback(core.state.lastChatFeedback);
  const chatFeedbackDisplay = () => core.describeSemanticFeedback(chatFeedback(), locale());
  const chatControlsEnabled = () => chatCapability().enabled && !core.isAgentChatInFlight();
  const gameplaySummary = () => core.buildGameplaySummary(locale());
  const blockerLabel = () => {
    const kind = gameplaySummary()?.blockerKind;
    if (!kind) return tr(locale(), "无阻塞", "No blocker");
    return pixelWorldBlockerPresentation(kind, locale()).label;
  };
  const receiptLabel = () =>
    gameplaySummary()?.executionStateLabel
      || gameplaySummary()?.recentFeedback?.stage
      || tr(locale(), "等待回执", "Waiting");
  const chatHistory = () =>
    core.state.chatHistory
      .filter((entry) => entry.agentId === agentId() || entry.targetAgentId === agentId())
      .slice(0, 12);
  const chatDraftMessage = () => {
    draftRevision();
    return String(core.state.chatDraft.message || "");
  };
  const updateChatDraft = (nextText) => {
    core.state.chatDraft.message = String(nextText || "");
    core.state.chatDraft.dirty = Boolean(core.state.chatDraft.message);
    setDraftRevision((n) => n + 1);
  };
  const quickChatPrompts = () => [
    {
      label: tr(locale(), "汇报状态与阻塞", "Report status & blockers"),
      text: tr(locale(), "请汇报当前执行进度、所在位置与活跃阻塞原因。", "Report your current progress, location, and active blockers."),
    },
    {
      label: tr(locale(), "优先推进当前目标", "Prioritize current goal"),
      text: tr(locale(), "请优先推进当前主目标，并在关键节点回传执行进展。", "Prioritize advancing the primary objective and report key milestones."),
    },
    {
      label: tr(locale(), "核查资源与补给缺口", "Check supply gaps"),
      text: tr(locale(), "请核查周边资源与微仓补给缺口，给出可执行补救步骤。", "Check local resources and supply bottlenecks and propose actionable next steps."),
    },
  ];
  const focusComposer = () => {
    document.querySelector("#viewer-focus-command-drawer #agent-chat-message")?.focus();
  };
  return (
    <div id="viewer-command-console" class="pixel-world-focus-command-surface stack">
      <Show
        when={agentId()}
        fallback={<div class="empty">{tr(locale(), "先选中一个行动体，才能在电影视图里直接下指令。", "Select an agent to issue direct commands in Cinematic View.")}</div>}
      >
        <div class="badge-row">
          <span class="badge badge--accent">{tr(locale(), "当前交互目标", "Current Target")}</span>
          <span class="badge">{agentName()}</span>
          <Show when={bindingBadgeLabel()}>
            <span class="badge" title={binding()?.playerId ? `boundPlayer=${binding().playerId}` : undefined}>{bindingBadgeLabel()}</span>
          </Show>
          <span class={chatCapability().enabled ? "badge badge--good" : "badge badge--warn"}>
            {chatCapability().enabled ? tr(locale(), "聊天可用", "Chat Ready") : tr(locale(), "聊天受限", "Chat Limited")}
          </span>
        </div>
        <div class="pixel-world-focus-command-tray" data-chat-ready={chatControlsEnabled() ? "true" : "false"}>
          <div class="pixel-world-focus-command-chip pixel-world-focus-command-chip--target">
            <span>{tr(locale(), "目标", "Target")}</span>
            <strong>{agentName()}</strong>
            <em>{tr(locale(), "可交互行动体", "Interactive agent")}</em>
          </div>
          <div class="pixel-world-focus-command-chip pixel-world-focus-command-chip--blocker" data-blocker-present={blockerLabel() !== tr(locale(), "无阻塞", "No blocker") ? "true" : "false"}>
            <span>{tr(locale(), "阻塞", "Blocker")}</span>
            <strong>{blockerLabel()}</strong>
          </div>
          <div class="pixel-world-focus-command-chip pixel-world-focus-command-chip--receipt">
            <span>{tr(locale(), "回执", "Receipt")}</span>
            <strong>{receiptLabel()}</strong>
          </div>
          <button
            type="button"
            class="pixel-world-focus-command-chip pixel-world-focus-command-chip--primary"
            data-chat-send="1"
            disabled={!chatControlsEnabled()}
            onClick={() => core.sendAgentChat(agentId(), core.state.chatDraft.message)}
          >
            {tr(locale(), "发送聊天", "Send Chat")}
          </button>
        </div>
        <Show when={!chatCapability().enabled}>
          <div class="empty">{chatCapability().reason}</div>
        </Show>
        <div class="panel panel--nested">
          <div class="panel__header">
            <div class="stack stack--compact">
              <div class="panel__eyebrow">{tr(locale(), "指挥面板", "Command Surface")}</div>
              <div class="panel__title">{tr(locale(), "行动体聊天", "Agent Chat")}</div>
              <div class="panel__meta-copy">
                {tr(
                  locale(),
                  "给当前目标发消息并读取反馈。",
                  "Message the current target and read feedback.",
                )}
              </div>
            </div>
          </div>
          <div class="panel__body stack">
            <div class="field">
              <SafeAlternativePanel core={core} locale={locale()} />
              <Show when={chatControlsEnabled()}>
                <div class="chat-quick-prompts" data-testid="focus-chat-quick-prompts" role="group" aria-label={tr(locale(), "快捷指令模板", "Quick command templates")}>
                  <For each={quickChatPrompts()}>
                    {(preset, index) => (
                      <button
                        type="button"
                        class="chat-quick-prompt-chip"
                        data-testid={`focus-chat-quick-prompt-${index()}`}
                        onClick={() => {
                          updateChatDraft(preset.text);
                          focusComposer();
                        }}
                      >
                        {preset.label}
                      </button>
                    )}
                  </For>
                </div>
              </Show>
              <label for="agent-chat-message">{tr(locale(), "消息", "Message")}</label>
              <textarea
                id="agent-chat-message"
                rows="3"
                placeholder={tr(locale(), "给当前选中的行动体发一条消息", "Send a message to the selected agent")}
                disabled={!chatControlsEnabled()}
                value={chatDraftMessage()}
                aria-keyshortcuts="Control+Enter Meta+Enter"
                onInput={(event) => updateChatDraft(event.currentTarget.value)}
                onKeyDown={(event) => handleAgentChatComposerKeyDown(event, {
                  enabled: chatControlsEnabled(),
                  onSubmit: () => core.sendAgentChat(agentId(), core.state.chatDraft.message),
                })}
              />
            </div>
            <div class="toolbar chat-submit-toolbar">
              <button
                type="button"
                data-chat-send="1"
                disabled={!chatControlsEnabled()}
                onClick={() => core.sendAgentChat(agentId(), core.state.chatDraft.message)}
              >
                {tr(locale(), "发送聊天", "Send Chat")}
              </button>
              <Show when={chatControlsEnabled() && chatDraftMessage().trim().length > 0}>
                <button
                  type="button"
                  class="chat-clear-draft-btn"
                  data-testid="focus-chat-clear-draft"
                  onClick={() => {
                    updateChatDraft("");
                    focusComposer();
                  }}
                >
                  {tr(locale(), "清空草稿", "Clear draft")}
                </button>
              </Show>
              <span class="chat-shortcut-hint" data-chat-shortcut-hint="true">
                {tr(locale(), "Ctrl / ⌘ + Enter 快速发送", "Ctrl / ⌘ + Enter to send")}
              </span>
            </div>
            <Show when={chatFeedback()} fallback={<div class="empty">{tr(locale(), "还没有聊天反馈。", "No chat feedback yet.")}</div>}>
              {(feedback) => (
                <div class="feedback-card">
                  <div class="badge-row">
                    <span class={chatFeedbackDisplay().badgeClass}>{chatFeedbackDisplay().label}</span>
                    <Show when={chatFeedbackDisplay().code}>
                      <span class="badge">{`code=${chatFeedbackDisplay().code}`}</span>
                    </Show>
                  </div>
                  <div class="feedback-summary">{chatFeedbackDisplay().summary}</div>
                  <Show when={chatFeedbackDisplay().detail}>
                    <div class="feedback-detail">{chatFeedbackDisplay().detail}</div>
                  </Show>
                  <PixelRawDiagnostics locale={locale} value={feedback} />
                </div>
              )}
            </Show>
            <div>
              <div class="panel__title panel__title--spaced">{tr(locale(), "消息流", "Message Flow")}</div>
              <div class="event-list">
                <Show when={chatHistory().length > 0} fallback={<div class="empty">{tr(locale(), "这个行动体还没有聊天历史。", "No chat history for this agent yet.")}</div>}>
                  <For each={chatHistory()}>
                    {(entry) => (
                      <div class={chatEntryCardClass(entry)}>
                        <div class="event-card__title">
                          <span>{chatEntryTitle(entry, locale())}</span>
                        </div>
                        <div class="event-card__meta">{chatEntryMeta(entry, locale())}</div>
                        <div class="feedback-summary">{entry.message || tr(locale(), "没有消息正文。", "No message body.")}</div>
                        <PixelRawDiagnostics locale={locale} value={entry} />
                      </div>
                    )}
                  </For>
                </Show>
              </div>
            </div>
          </div>
        </div>
      </Show>
    </div>
  );
}
