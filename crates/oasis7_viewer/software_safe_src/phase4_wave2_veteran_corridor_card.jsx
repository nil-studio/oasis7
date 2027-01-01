import { For, Show, createSignal } from "solid-js";
import { buildLocalChroniclePostcardExport } from "./phase4_wave2_surface.js";

const TOKEN_LABELS = {
  storm_warning: ["风暴预警", "Storm warning"],
  corridor_deadline: ["走廊交割窗", "Corridor window"],
  beacon_sos: ["信标求救", "Beacon SOS"],
  storm_hardened_hauler: ["抗风暴货运", "Storm-hardened hauler"],
  frontier_scout: ["前线勘测", "Frontier scout"],
  crisis_responder: ["危机抢修", "Crisis responder"],
  active: ["生效中", "Active"],
  suspended: ["已暂停", "Suspended"],
  retired: ["已退役", "Retired"],
  pending: ["待生效", "Pending"],
};

function formatToken(raw, isZh) {
  const key = String(raw || "").trim();
  if (!key) return "";
  const hit = TOKEN_LABELS[key] || TOKEN_LABELS[key.toLowerCase()];
  if (hit) return isZh ? hit[0] : hit[1];
  return key.replace(/_/g, " ");
}

function fmtMeritSummary(mt, isZh) {
  const cr = mt.corridorReliability ?? {};
  const fu = mt.frontierSurveyUtility ?? {};
  const cs = mt.crisisSteward ?? {};
  const corridorDone = (cr.on_time ?? 0) + (cr.grace_cured ?? 0) + (cr.storm_exempt ?? 0);
  const surveyDone = (fu.pioneer_windows ?? 0) + (fu.blueprint_editions ?? 0);
  const crisisDone = (cs.beacon_resupplies ?? 0) + (cs.depot_escorts ?? 0) + (cs.post_storm_repairs ?? 0);
  return isZh
    ? `第${mt.tenureGeneration}任 · 走廊履约 ${corridorDone} · 前线勘测 ${surveyDone} · 危机护航 ${crisisDone}（展开明细）`
    : `Tenure #${mt.tenureGeneration} · Corridor ${corridorDone} · Survey ${surveyDone} · Crisis ${crisisDone} (details)`;
}

function fmtMeritDetail(mt, isZh) {
  const [cr, fu, cs] = [mt.corridorReliability ?? {}, mt.frontierSurveyUtility ?? {}, mt.crisisSteward ?? {}];
  return isZh
    ? `走廊按时 ${cr.on_time ?? 0} / 宽限补齐 ${cr.grace_cured ?? 0} / 风暴豁免 ${cr.storm_exempt ?? 0} / 缺口违约 ${cr.shortfall ?? 0} · 先驱消费 ${fu.pioneer_windows ?? 0} / 蓝图共创 ${fu.blueprint_editions ?? 0} · 信标补给 ${cs.beacon_resupplies ?? 0} / 微仓护航 ${cs.depot_escorts ?? 0} / 灾后抢修 ${cs.post_storm_repairs ?? 0}`
    : `Corridor On-Time ${cr.on_time ?? 0} / Grace ${cr.grace_cured ?? 0} / Storm-Exempt ${cr.storm_exempt ?? 0} / Shortfall ${cr.shortfall ?? 0} · Pioneer ${fu.pioneer_windows ?? 0} / Blueprints ${fu.blueprint_editions ?? 0} · Beacon ${cs.beacon_resupplies ?? 0} / Depot Escort ${cs.depot_escorts ?? 0} / Post-Storm Repair ${cs.post_storm_repairs ?? 0}`;
}

export function Phase4Wave2VeteranCorridorCard(props) {
  const zh = () => String(typeof props.locale === "function" ? props.locale() : props.locale || "en").toLowerCase().startsWith("zh");
  const [downloadUrl, setDownloadUrl] = createSignal(null);
  const [exportError, setExportError] = createSignal("");

  const triggerLocalDownload = (seed) => {
    try {
      const url = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(buildLocalChroniclePostcardExport(seed).svgText)}`;
      setExportError("");
      setDownloadUrl(url);
      if (typeof document !== "undefined") {
        const a = Object.assign(document.createElement("a"), { href: url, download: "oasis7-chronicle-card.svg" });
        a.style.display = "none";
        document.body?.appendChild(a);
        a.click();
        a.remove();
      }
    } catch {
      setDownloadUrl(null);
      setExportError(
        zh()
          ? "编年史明信片本地导出失败，请检查快照边界数据后重试。"
          : "Chronicle postcard export failed; check snapshot bounds and retry.",
      );
    }
  };

  return (
    <Show when={props.surface}>
      {(v) => (
        <section class="card" data-testid="phase4-wave2-veteran-corridor-card">
          <Show when={v().tacticalDigest}>
            {(td) => (
              <>
                <Show when={td().unknownCount > 0}>
                  <div class="badge-row" role="status" data-testid="phase4-wave2-prior-unknown-banner">
                    <span class="badge badge--warn">
                      {zh()
                        ? `未决结果待对账 (${td().unknownCount})`
                        : `Pending outcomes awaiting reconciliation (${td().unknownCount})`}
                    </span>
                  </div>
                </Show>
                <Show when={td().pinnedDilemmas.length > 0}>
                  <div class="badge-row" data-testid="phase4-wave2-pinned-dilemmas">
                    <For each={td().pinnedDilemmas}>
                      {(p) => <span class="badge badge--warn">{`${p.headline}${p.deadline_tick != null ? ` (#${p.deadline_tick})` : ""}`}</span>}
                    </For>
                  </div>
                </Show>
                <Show when={td().activeCountdowns.length > 0}>
                  <div class="badge-row" data-testid="phase4-wave2-active-countdowns">
                    <For each={td().activeCountdowns}>
                      {(w) => (
                        <span class="badge">
                          {zh()
                            ? `${formatToken(w.kind, true)} · ${w.subject_id} 剩余 ${w.remaining_ticks}`
                            : `${formatToken(w.kind, false)} · ${w.subject_id} (${w.remaining_ticks}t)`}
                        </span>
                      )}
                    </For>
                  </div>
                </Show>
                <Show when={td().recentTriplets.length > 0}>
                  <div class="feedback-detail" data-testid="phase4-wave2-recent-triplets">
                    <For each={td().recentTriplets}>
                      {(r) => <div>{`${r.action_label} → ${r.outcome_label} · ${r.impact_label}`}</div>}
                    </For>
                  </div>
                </Show>
              </>
            )}
          </Show>
          <div class="badge-row">
            <span class="badge badge--accent">
              {zh() ? "老兵教条 · 快速走廊 · 三轨实绩" : "Veteran Doctrines · Fast Corridor · 3-Track Merit"}
            </span>
            <Show when={v().corridor}>
              {(c) => (
                <span class="badge badge--good" data-testid="phase4-wave2-corridor-badge">
                  {`${c().corridor_id} (${c().checkpoints_closed}/${c().checkpoints_total})`}
                </span>
              )}
            </Show>
          </div>
          <Show when={v().doctrines.length > 0}>
            <div class="badge-row" data-testid="phase4-wave2-doctrine-list">
              <For each={v().doctrines}>
                {(d) => (
                  <span class="badge">
                    {`#${d.slot} ${formatToken(d.kind, zh())}${d.pinned ? " ★" : ""} · ${formatToken(d.state, zh())}`}
                  </span>
                )}
              </For>
            </div>
          </Show>
          <Show when={v().meritTracks}>
            {(m) => (
              <details class="diagnostic" data-testid="phase4-wave2-merit-tracks">
                <summary>{fmtMeritSummary(m(), zh())}</summary>
                <div class="feedback-detail">{fmtMeritDetail(m(), zh())}</div>
              </details>
            )}
          </Show>
          <Show when={v().chronicleSeed}>
            {(seed) => (
              <div class="stack stack--compact">
                <div class="badge-row">
                  <button
                    type="button"
                    class="btn btn--compact"
                    data-testid="phase4-wave2-chronicle-export-btn"
                    onClick={() => triggerLocalDownload(seed())}
                  >
                    {zh() ? "本地脱敏导出编年史明信片" : "Export Local Redacted Chronicle Card"}
                  </button>
                  <Show when={downloadUrl()}>
                    {(u) => (
                      <span role="status" data-testid="phase4-wave2-chronicle-status">
                        <a
                          class="badge badge--good"
                          href={u()}
                          download="oasis7-chronicle-card.svg"
                          data-testid="phase4-wave2-chronicle-download"
                        >
                          {zh() ? "已生成 · 保存本地明信片" : "Ready · Save Local Postcard"}
                        </a>
                      </span>
                    )}
                  </Show>
                </div>
                <Show when={exportError()}>
                  <div role="alert" class="feedback-detail" data-testid="phase4-wave2-chronicle-error">
                    {exportError()}
                  </div>
                </Show>
              </div>
            )}
          </Show>
        </section>
      )}
    </Show>
  );
}
