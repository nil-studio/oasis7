import { InlineHelpTip } from "./viewer_ui_cards.jsx";
import { getPhase4MidgameHelpUnit } from "./viewer_phase4_playability_escort.js";
import { For, Show, createMemo } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import {
  describeSiteBeaconSummary,
  describeSpatialCrisisSummary,
  formatBeaconMaterialLabel,
  resolveEffectiveSiteBeacons,
  resolveEffectiveSpatialCrises,
} from "./pixel_world_beacons_crises.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
} from "./pixel_world_identity.js";

function formatAxisKm(cmVal) {
  const num = Number(cmVal);
  if (!Number.isFinite(num)) return "";
  const m = num / 100;
  return m >= 1000
    ? `${(m / 1000).toFixed(1).replace(/\.0$/, "")} km`
    : `${Math.round(m)} m`;
}

function formatWorldCoords(pos) {
  const x = formatAxisKm(pos?.x_cm ?? pos?.xCm);
  const y = formatAxisKm(pos?.y_cm ?? pos?.yCm);
  return x && y ? `${x}, ${y}` : "";
}

function resolveNearestControllableAgents(targetPos, isZh) {
  const model = core.state.snapshot?.model || {};
  const allAgents = Object.values(model.agents || {}).filter((a) => a?.id);
  const visible = allAgents.filter((a) => core.isAgentVisibleToCurrentSession(a.id));
  const pool = visible.length > 0 ? visible : allAgents;
  const rows = pool.map((agent) => {
    const distCm = targetPos && agent?.pos
      ? Math.hypot(Number(agent.pos.x_cm) - Number(targetPos.x_cm), Number(agent.pos.y_cm) - Number(targetPos.y_cm))
      : null;
    return {
      agent,
      id: agent.id,
      label: pixelWorldReadableAgentLabel(agent, agent.id, isZh),
      distCm,
      distText: Number.isFinite(distCm) ? formatAxisKm(distCm) : "",
      isControllable: Boolean(core.isAgentVisibleToCurrentSession(agent.id)),
    };
  });
  rows.sort((a, b) => (a.distCm ?? Infinity) - (b.distCm ?? Infinity));
  return rows;
}

function dispatchStagePan(kind, id, pos = null) {
  if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    window.dispatchEvent(new CustomEvent("oasis7:pixel-world-pan-to-entity", {
      detail: { kind, id, pos },
    }));
  }
}

export function BeaconCrisisInspectorCard(props) {
  const localeStr = () => (typeof props.locale === "function" ? props.locale() : props.locale || "en");
  const isZh = () => core.isLocaleZh(localeStr());
  const tr = (zh, en) => (isZh() ? zh : en);

  const kind = () => String(props.selectedKind?.() || core.state.selectedKind || "").trim();
  const targetId = () => String(props.selectedId?.() || core.state.selectedId || "").trim();
  const locationsMap = () => core.state.snapshot?.model?.locations || {};

  const activeBeacon = createMemo(() => {
    if (kind() !== "site_beacon" || !targetId()) return null;
    const rs = typeof props.renderState === "function" ? props.renderState() : null;
    return resolveEffectiveSiteBeacons(rs).find((b) => b.id === targetId())
      || (core.state.selectedKind === "site_beacon" ? core.state.selectedObject : null)
      || null;
  });

  const activeCrisis = createMemo(() => {
    if (kind() !== "spatial_crisis" || !targetId()) return null;
    const rs = typeof props.renderState === "function" ? props.renderState() : null;
    return resolveEffectiveSpatialCrises(rs).find((c) => c.id === targetId())
      || (core.state.selectedKind === "spatial_crisis" ? core.state.selectedObject : null)
      || null;
  });

  const selectTarget = (target) => {
    if (!target?.kind || !target?.id) return;
    if (typeof props.onSelectTarget === "function") {
      props.onSelectTarget(target);
    } else {
      core.applySelection?.(target, { preserveInteractionDrafts: true });
    }
  };

  const prefillAgentDraftAndSelect = (agentId, draftMessage, riskPosture = null) => {
    if (!agentId) return;
    selectTarget({ kind: "agent", id: agentId });
    core.updateChatDraftIntent({
      agentId,
      message: draftMessage,
      dirty: true,
      ...(riskPosture ? { riskPosture } : {}),
    });
    props.onDraftPrefilled?.(draftMessage, riskPosture);
    core.scheduleChatComposerFocusHandoffIntent({ agentId });
  };

  return (
    <>
      <Show when={activeBeacon()}>
        {(bcn) => {
          const summary = () => describeSiteBeaconSummary(bcn(), isZh());
          const hostId = () => bcn().location_id || bcn().site_id || "";
          const hostLoc = () => (hostId() ? locationsMap()[hostId()] : null);
          const hostName = () => (hostId() ? pixelWorldReadableLocationLabel(hostLoc(), hostId(), isZh()) : tr("独立信标坐标", "Standalone Beacon"));
          const coords = () => formatWorldCoords(bcn().pos || hostLoc()?.pos);
          const qty = () => Number(bcn().remaining_qty) || 0;
          const price = () => Number(bcn().unit_price_electricity_or_oc) || 0;
          const currency = () => (String(bcn().settlement_currency || "electricity").toLowerCase().includes("oc") ? "OC" : "⚡");
          const totalQuote = () => (qty() > 0 && price() > 0 ? `${qty() * price()}${currency()}` : "-");
          const matLabel = () => formatBeaconMaterialLabel(bcn().material_kind || bcn().label, isZh());
          const title = () => ((bcn().label && bcn().label !== bcn().material_kind) ? bcn().label : summary().chip);
          const nearest = () => resolveNearestControllableAgents(bcn().pos || hostLoc()?.pos, isZh())[0] || null;

          const handleDraftFulfill = () => {
            const rover = nearest();
            if (!rover?.isControllable) return;
            const actionVerb = summary().isBuy
              ? tr("交割交付", "deliver & fulfill")
              : tr("采购提货", "procure & pick up");
            const draft = isZh()
              ? `请前往 ${hostName()} 响应信标挂单「${title()}」：${actionVerb} ${matLabel()} ×${qty() || 1}（单价 ${price()}${currency()}），出发前核查电量与微仓余量。`
              : `Proceed to ${hostName()} to respond to beacon "${title()}": ${actionVerb} ${matLabel()} x${qty() || 1} (${price()}${currency()}/u) after verifying reserve power.`;
            prefillAgentDraftAndSelect(rover.id, draft);
          };

          return (
            <section
              class={`card beacon-crisis-inspector-card ${summary().isBuy ? "beacon-crisis-inspector-card--buy" : "beacon-crisis-inspector-card--sell"}`}
              data-beacon-crisis-inspector="site_beacon"
              data-inspector-id={bcn().id}
            >
              <div class="badge-row">
                <span class={summary().isBuy ? "badge badge--good" : "badge badge--warn"}>
                  {summary().isBuy ? tr("◈ 求购信标挂单", "◈ Demand / Buy Beacon") : tr("◈ 挂售信标挂单", "◈ Supply / Sell Beacon")}
                </span>
                {(() => { const h = getPhase4MidgameHelpUnit("H10", localeStr()); return <InlineHelpTip id={h.id} locale={localeStr()} label={h.label} title={h.title} lines={h.lines} />; })()}
                <Show when={bcn().co_located_fulfillable}>
                  <span class="badge badge--accent">{tr("✓ 同址即刻可交割", "✓ Co-located Fulfillable")}</span>
                </Show>
                <Show when={coords()}>
                  <span class="badge">{coords()}</span>
                </Show>
              </div>

              <div class="beacon-crisis-inspector__title">{title()}</div>

              <div class="beacon-crisis-grid">
                <div class="beacon-crisis-cell">
                  <span>{tr("挂单标的", "Order Material")}</span>
                  <strong>{`${matLabel()}${qty() > 0 ? ` ×${qty()}` : ""}`}</strong>
                </div>
                <div class="beacon-crisis-cell">
                  <span>{tr("结算单价与总额", "Unit & Total Quote")}</span>
                  <strong>{price() > 0 ? tr(`单价 ${price()}${currency()} · 总计 ${totalQuote()}`, `${price()}${currency()}/u · Total ${totalQuote()}`) : "-"}</strong>
                </div>
                <div class="beacon-crisis-cell">
                  <span>{tr("剩余有效窗口", "Remaining TTL")}</span>
                  <strong>{Number(bcn().remaining_ttl_ticks) > 0 ? `${bcn().remaining_ttl_ticks} Tick` : tr("长期有效", "Active")}</strong>
                </div>
                <div class="beacon-crisis-cell">
                  <span>{tr("宿主微仓站点", "Host Micro-Depot")}</span>
                  <Show when={hostId()} fallback={<strong>{hostName()}</strong>}>
                    <button
                      type="button"
                      class="beacon-crisis-link-pill"
                      data-beacon-host-jump={hostId()}
                      onClick={() => {
                        selectTarget({ kind: "location", id: hostId() });
                        dispatchStagePan("location", hostId(), hostLoc()?.pos);
                      }}
                    >
                      {`${hostName()} →`}
                    </button>
                  </Show>
                </div>
              </div>

              <Show when={nearest()}>
                {(rover) => (
                  <div
                    class="beacon-crisis-rover-bar"
                    data-beacon-nearest-rover={rover().id}
                    data-beacon-rover-controllable={rover().isControllable ? "true" : "false"}
                  >
                    <span>
                      {rover().isControllable
                        ? tr(
                          `最近可控行动体：${rover().label}${rover().distText ? ` · 距此 ${rover().distText}` : ""}`,
                          `Nearest controllable rover: ${rover().label}${rover().distText ? ` · ${rover().distText}` : ""}`,
                        )
                        : tr(
                          `最近可见行动体（只读，尚未绑定控制权）：${rover().label}${rover().distText ? ` · 距此 ${rover().distText}` : ""}`,
                          `Nearest observed rover (read-only; bind your Agent to dispatch): ${rover().label}${rover().distText ? ` · ${rover().distText}` : ""}`,
                        )}
                    </span>
                  </div>
                )}
              </Show>

              <div class="beacon-crisis-actions">
                <Show
                  when={nearest()?.isControllable}
                  fallback={(
                    <Show when={nearest()}>
                      <span class="feedback-detail" data-testid="beacon-readonly-rover-hint">
                        {tr("当前会话未绑定可控行动体，暂不支持拟定调度草稿。", "No controllable rover bound in this session; order drafting is unavailable.")}
                      </span>
                    </Show>
                  )}
                >
                  <button
                    type="button"
                    class="beacon-crisis-draft-btn beacon-crisis-draft-btn--primary"
                    data-testid="beacon-draft-fulfillment-btn"
                    onClick={handleDraftFulfill}
                  >
                    {tr("⚡ 拟定交割调度草稿", "⚡ Draft Fulfillment Order")}
                  </button>
                </Show>
                <button
                  type="button"
                  class="beacon-crisis-draft-btn"
                  data-testid="beacon-center-camera-btn"
                  onClick={() => dispatchStagePan("site_beacon", bcn().id, bcn().pos)}
                >
                  {tr("⊕ 视野居中", "⊕ Center View")}
                </button>
              </div>
            </section>
          );
        }}
      </Show>

      <Show when={activeCrisis()}>
        {(crisis) => {
          const meta = () => describeSpatialCrisisSummary(crisis(), isZh());
          const hostId = () => crisis().location_id || "";
          const hostLoc = () => (hostId() ? locationsMap()[hostId()] : null);
          const hostName = () => (hostId() ? pixelWorldReadableLocationLabel(hostLoc(), hostId(), isZh()) : tr("干线走廊空域", "Open Corridor Sector"));
          const coords = () => formatWorldCoords(crisis().pos);
          const rovers = () => resolveNearestControllableAgents(crisis().pos, isZh());
          const exposedRovers = () => rovers().filter((r) => Number.isFinite(r.distCm) && r.distCm <= 2_200_000);
          const primaryRover = () => exposedRovers().find((r) => r.isControllable) || rovers().find((r) => r.isControllable) || exposedRovers()[0] || rovers()[0] || null;
          const lead = () => Number(crisis().remaining_lead_ticks);
          const dur = () => Number(crisis().expected_active_duration_ticks);
          const sev = () => Number(crisis().severity) || 3;

          const handleDraftEvac = () => {
            const rover = primaryRover();
            if (!rover?.isControllable) return;
            const timing = Number.isFinite(lead()) && lead() > 0
              ? tr(`将在 ${lead()} Tick 后抵达`, `arrives in ${lead()} ticks`)
              : tr("已进入生效期", "is currently active");
            const draft = isZh()
              ? `空间危机「${meta().name}」${timing}（严重度 ${sev()}/5），请立即切换遇险即停护栏、锁紧备用电力并撤离高风险走廊。`
              : `Spatial crisis "${meta().name}" ${timing} (severity ${sev()}/5); switch to halt-on-risk guardrails, preserve reserve power, and clear exposed corridors.`;
            prefillAgentDraftAndSelect(rover.id, draft, "halt_on_risk");
          };

          return (
            <section
              class={`card beacon-crisis-inspector-card ${meta().isForecast ? "beacon-crisis-inspector-card--forecast" : "beacon-crisis-inspector-card--active-crisis"}`}
              data-beacon-crisis-inspector="spatial_crisis"
              data-inspector-id={crisis().id}
            >
              <div class="badge-row">
                <span class="badge badge--warn">{meta().chip}</span>
                {(() => { const h = getPhase4MidgameHelpUnit("H10", localeStr()); return <InlineHelpTip id={`${h.id}-crisis`} locale={localeStr()} label={h.label} title={h.title} lines={h.lines} />; })()}
                <span class="badge">{tr(`严重度 ${sev()} / 5`, `Severity ${sev()} / 5`)}</span>
                <Show when={coords()}>
                  <span class="badge">{coords()}</span>
                </Show>
              </div>

              <div class="beacon-crisis-inspector__title">{meta().name}</div>

              <div class="beacon-crisis-grid">
                <div class="beacon-crisis-cell">
                  <span>{tr("灾害阶段", "Crisis Phase")}</span>
                  <strong>
                    {meta().isForecast
                      ? (Number.isFinite(lead()) && lead() > 0
                        ? tr(`前锋逼近 · 倒计时 ${lead()} Tick`, `Forecast · T-${lead()} ticks`)
                        : tr("前锋逼近 · 倒计时 - Tick", "Forecast · timing pending"))
                      : tr("生效期 · 当前造成途损/耗电", "Active · Inflicting sector loss")}
                  </strong>
                </div>
                <div class="beacon-crisis-cell">
                  <span>{tr("预计持续窗口", "Expected Duration")}</span>
                  <strong>{Number.isFinite(dur()) && dur() > 0 ? tr(`预计持续 ${dur()} Tick`, `${dur()} Ticks`) : tr("待评估", "Pending")}</strong>
                </div>
                <div class="beacon-crisis-cell">
                  <span>{tr("推荐护栏姿态", "Recommended Posture")}</span>
                  <strong>{tr("遇险即停 (Halt on Risk)", "Halt on Risk")}</strong>
                </div>
                <div class="beacon-crisis-cell">
                  <span>{tr("关联受影响扇区", "Affected Sector")}</span>
                  <Show when={hostId()} fallback={<strong>{hostName()}</strong>}>
                    <button
                      type="button"
                      class="beacon-crisis-link-pill"
                      data-crisis-sector-jump={hostId()}
                      onClick={() => {
                        selectTarget({ kind: "location", id: hostId() });
                        dispatchStagePan("location", hostId(), hostLoc()?.pos);
                      }}
                    >
                      {`${hostName()} →`}
                    </button>
                  </Show>
                </div>
              </div>

              <Show when={crisis().post_storm_outcrop || crisis().in_emergency_window != null}>
                <div class="beacon-crisis-rover-bar" data-testid="crisis-upside-summary">
                  <Show when={crisis().in_emergency_window != null}>
                    <span class={crisis().in_emergency_window ? "badge badge--good" : "badge"}>
                      {crisis().in_emergency_window
                        ? tr("⚡ 紧急救援窗口开启", "⚡ Emergency Relief Open")
                        : tr("救援窗口已关闭", "Relief Closed")}
                    </span>
                  </Show>
                  <Show when={crisis().post_storm_outcrop}>
                    {(outcrop) => {
                      const matLabel = () => formatBeaconMaterialLabel(outcrop().bonus_material, isZh());
                      const expTick = () => Number(outcrop().expires_at_tick);
                      const expSuffixZh = () => (Number.isFinite(expTick()) && expTick() > 0 ? ` (截止 T${expTick()})` : "");
                      const expSuffixEn = () => (Number.isFinite(expTick()) && expTick() > 0 ? ` (exp T${expTick()})` : "");
                      return (
                        <span class="badge badge--accent">
                          {tr(
                            `暴后矿脉 ${matLabel()} ×${outcrop().bonus_qty}${expSuffixZh()}`,
                            `Outcrop ${matLabel()} ×${outcrop().bonus_qty}${expSuffixEn()}`,
                          )}
                        </span>
                      );
                    }}
                  </Show>
                </div>
              </Show>

              <Show when={exposedRovers().length > 0}>
                <div class="beacon-crisis-rover-bar beacon-crisis-rover-bar--warn" data-crisis-exposed-rovers>
                  <span>{tr("⚠ 锋面暴露行动体：", "⚠ Exposed rovers:")}</span>
                  <For each={exposedRovers()}>
                    {(r) => (
                      <button
                        type="button"
                        class="beacon-crisis-link-pill"
                        onClick={() => selectTarget({ kind: "agent", id: r.id })}
                      >
                        {`${r.label}${r.distText ? ` (${r.distText})` : ""}`}
                      </button>
                    )}
                  </For>
                </div>
              </Show>

              <div class="beacon-crisis-actions">
                <Show
                  when={primaryRover()?.isControllable}
                  fallback={(
                    <Show when={primaryRover()}>
                      <span class="feedback-detail" data-testid="crisis-readonly-rover-hint">
                        {tr("当前会话未绑定可控行动体，暂不支持拟定避险草稿。", "No controllable rover bound in this session; order drafting is unavailable.")}
                      </span>
                    </Show>
                  )}
                >
                  <button
                    type="button"
                    class="beacon-crisis-draft-btn beacon-crisis-draft-btn--warn"
                    data-testid="crisis-draft-evac-btn"
                    onClick={handleDraftEvac}
                  >
                    {tr("🛡 拟定避险稳压草稿", "🛡 Draft Storm Hold Order")}
                  </button>
                </Show>
                <button
                  type="button"
                  class="beacon-crisis-draft-btn"
                  data-testid="crisis-center-camera-btn"
                  onClick={() => dispatchStagePan("spatial_crisis", crisis().id, crisis().pos)}
                >
                  {tr("⊕ 视野居中", "⊕ Center View")}
                </button>
              </div>
            </section>
          );
        }}
      </Show>
    </>
  );
}
