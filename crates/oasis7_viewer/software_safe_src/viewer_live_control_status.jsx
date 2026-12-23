import { Show } from "solid-js";

export function LiveControlStatus(props) {
  const locale = () => props.locale();
  const observation = () => props.state.liveControlState;
  const tone = () => (!observation()?.verified ? "unconfirmed" : observation().paused ? "paused" : "enabled");
  return <Show when={props.state.controlProfile === "live"}>
    <aside
      role="status"
      aria-label={props.tr(locale(), "Viewer 决策调度", "Viewer decision scheduling")}
      data-viewer-overlay="control-state"
      data-live-control-tone={tone()}
      class="live-control-hud"
    >
      <div class="live-control-hud__bar">
        <span class="live-control-hud__dot" aria-hidden="true" />
        <strong class="live-control-hud__headline">{!observation()?.verified
          ? props.tr(locale(), "Viewer 调度状态未确认", "Viewer scheduling state unconfirmed")
          : observation().paused
            ? props.tr(locale(), "Viewer 新决策已暂停", "Viewer new decisions paused")
            : props.tr(locale(), "Viewer 新决策已启用", "Viewer new decisions enabled")}</strong>
        <Show when={props.state.liveControlPendingRequestId != null}>
          <span class="badge badge--warn live-control-hud__pending">{props.tr(locale(), "等待 Viewer 确认", "Awaiting Viewer confirmation")}</span>
        </Show>
        <details class="live-control-hud__details">
          <summary class="live-control-hud__summary">{props.tr(locale(), "在途说明", "In-flight note")}</summary>
          <div class="feedback-detail live-control-hud__note">{props.tr(locale(), "世界作业与已在途的请求仍可能继续。", "World jobs and requests already in flight may continue")}</div>
        </details>
      </div>
    </aside>
  </Show>;
}
