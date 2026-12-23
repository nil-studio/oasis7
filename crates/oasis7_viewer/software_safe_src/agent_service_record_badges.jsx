import { For, Show, createEffect, createSignal } from "solid-js";
import {
  MAX_CUSTOM_CALLSIGN_SCALARS,
  sanitizeCustomCallsign,
} from "./agent_service_record_model.js";

const CALLSIGN_STYLE = {
  "max-width": "12rem",
  overflow: "hidden",
  "text-overflow": "ellipsis",
  "white-space": "nowrap",
  display: "inline-block",
  "vertical-align": "bottom",
};

// Pure fact-derived veteran service record chips and owner_private callsign tag.
export function AgentServiceRecordBadges(props) {
  const zh = () => String(props.locale || "en").startsWith("zh");
  return (
    <Show when={props.view}>
      {(record) => (
        <div
          class="badge-row agent-service-record"
          data-service-record-badges
          data-service-record-agent={record().agentId}
        >
          <Show when={props.showSignature || record().visibleCustomCallsign}>
            <span
              class={record().visibleCustomCallsign ? "badge badge--accent" : "badge"}
              data-service-record-signature
              data-service-record-callsign-private={record().visibleCustomCallsign ? "1" : "0"}
              style={CALLSIGN_STYLE}
              title={record().displayLabel}
            >
              {props.showSignature
                ? `${zh() ? "签发" : "Signed"}: ${record().displayLabel}`
                : record().displayLabel}
            </span>
          </Show>
          <For each={record().badges}>
            {(chip) => (
              <span class="badge" data-service-badge={chip.kind}>
                {chip.label}
              </span>
            )}
          </For>
        </div>
      )}
    </Show>
  );
}

// Compact IME-safe inline owner-private custom callsign editor.
export function AgentCallsignEditor(props) {
  const zh = () => String(props.locale || "en").startsWith("zh");
  const [draft, setDraft] = createSignal(String(props.currentCallsign || ""));
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  createEffect(() => {
    void props.agentId;
    setDraft(String(props.currentCallsign || ""));
  });

  const submit = async (rawValue) => {
    const agentId = String(props.agentId || "").trim();
    const send = props.core?.sendAgencyControl;
    if (!agentId || typeof send !== "function" || busy()) return;
    const sanitized = sanitizeCustomCallsign(rawValue) || "";
    setBusy(true);
    setError("");
    try {
      const res = await send(
        agentId,
        { operation: "set_agent_custom_callsign", custom_callsign: sanitized },
        null,
        { awaitAck: true },
      );
      if (res && (res.ok === false || res.status === "error")) {
        setError(String(res.error?.message || res.reason || "rejected"));
      } else {
        setDraft(sanitized);
      }
    } catch (err) {
      setError(String(err?.message || err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div class="agent-callsign-editor" data-callsign-editor data-callsign-agent={props.agentId}>
      <input
        type="text"
        maxLength={MAX_CUSTOM_CALLSIGN_SCALARS * 2}
        data-callsign-input
        value={draft()}
        disabled={busy()}
        aria-label={zh() ? "私人代号（仅本人可见）" : "Private callsign (owner only)"}
        placeholder={zh() ? "私人代号（≤24字）" : "Private callsign (≤24)"}
        onInput={(event) => setDraft(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.isComposing || event.keyCode === 229) return;
          if (event.key === "Enter") {
            event.preventDefault();
            submit(draft());
          }
        }}
      />
      <button type="button" class="route-handoff-btn" data-callsign-save disabled={busy()} onClick={() => submit(draft())}>
        {zh() ? "保存" : "Save"}
      </button>
      <button type="button" class="route-handoff-btn" data-callsign-clear disabled={busy()} onClick={() => submit("")}>
        {zh() ? "清除" : "Clear"}
      </button>
      <Show when={error()}>
        <span class="badge badge--warn" data-callsign-error role="alert">{error()}</span>
      </Show>
    </div>
  );
}
