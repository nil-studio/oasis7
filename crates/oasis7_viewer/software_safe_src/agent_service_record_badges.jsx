import { For, Show } from "solid-js";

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
