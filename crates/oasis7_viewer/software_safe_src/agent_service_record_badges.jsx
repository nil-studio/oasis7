import { For, Show, createEffect, createSignal, createUniqueId } from "solid-js";
import { MAX_CUSTOM_CALLSIGN_SCALARS, sanitizeCustomCallsign } from "./agent_service_record_model.js";
import { tr } from "./viewer_i18n.js";

const CALLSIGN_STYLE = {
  "max-width": "12rem",
  overflow: "hidden",
  "text-overflow": "ellipsis",
  "white-space": "nowrap",
  display: "inline-block",
  "vertical-align": "bottom",
};

// Pure fact-derived veteran service record chips and owner_private callsign tag.
// Truncates long/CJK callsigns safely inside narrow drawers and falls back to
// canonicalLabel when visibleCustomCallsign is absent.
export function AgentServiceRecordBadges(props) {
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
                ? `${tr(props.locale, "签发", "Signed")}: ${record().displayLabel}`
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

export function AgentCallsignEditor(props) {
  const errorId = `callsign-error-${createUniqueId()}`;
  const [draft, setDraft] = createSignal(String(props.currentCallsign || ""));
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  createEffect(() => {
    void props.agentId;
    setDraft(String(props.currentCallsign || ""));
    setError("");
  });

  const submit = async (rawValue) => {
    const agentId = String(props.agentId || "").trim(), send = props.core?.sendAgencyControl;
    if (!agentId || typeof send !== "function" || busy()) return;
    const sanitized = sanitizeCustomCallsign(rawValue) || "";
    setBusy(true); setError("");
    try {
      const res = await send(agentId, { operation: "set_agent_custom_callsign", custom_callsign: sanitized }, null, { awaitAck: true });
      if (res && (res.ok === false || res.status === "error")) {
        const rawErr = String(res.error?.message || res.reason || "").trim();
        setError(rawErr || tr(props.locale, "代号保存被拒绝，请重试。", "Callsign update rejected. Please try again."));
      } else {
        setDraft(sanitized);
      }
    } catch (err) {
      setError(String(err?.message || err));
    } finally {
      setBusy(false);
    }
  };

  const canClear = () => Boolean(draft().trim() || String(props.currentCallsign || "").trim());

  return (
    <div class="agent-callsign-editor" data-callsign-editor data-callsign-agent={props.agentId}>
      <span class="agent-callsign-editor__prefix" aria-hidden="true">
        {tr(props.locale, "★ 代号", "★ Callsign")}
      </span>
      <input
        type="text"
        maxLength={MAX_CUSTOM_CALLSIGN_SCALARS * 2}
        data-callsign-input
        value={draft()}
        disabled={busy()}
        aria-busy={busy() ? "true" : undefined}
        aria-invalid={error() ? "true" : undefined}
        aria-describedby={error() ? errorId : undefined}
        aria-label={tr(props.locale, "私人代号（仅本人可见）", "Private callsign (owner only)")}
        placeholder={tr(props.locale, "私人代号（≤24字）", "Private callsign (≤24)")}
        onInput={(e) => { setDraft(e.currentTarget.value); if (error()) setError(""); }}
        onKeyDown={(e) => { if (!e.isComposing && e.keyCode !== 229 && e.key === "Enter") { e.preventDefault(); submit(draft()); } }}
      />
      <button type="button" class="route-handoff-btn" data-callsign-save disabled={busy()} aria-busy={busy() ? "true" : undefined} onClick={() => submit(draft())}>{busy() ? tr(props.locale, "保存中…", "Saving…") : tr(props.locale, "保存", "Save")}</button>
      <button type="button" class="route-handoff-btn" data-callsign-clear disabled={busy() || !canClear()} aria-busy={busy() ? "true" : undefined} onClick={() => submit("")}>{tr(props.locale, "清除", "Clear")}</button>
      <Show when={error()}><span id={errorId} class="badge badge--warn" data-callsign-error role="alert">{error()}</span></Show>
    </div>
  );
}
