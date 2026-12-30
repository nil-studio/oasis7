import { For, Show, createSignal } from "solid-js"; import { buildLocalChroniclePostcardExport } from "./phase4_wave2_surface.js";
const fmtMerit = (mt, isZh) => { const [cr, fu, cs] = [mt.corridorReliability ?? {}, mt.frontierSurveyUtility ?? {}, mt.crisisSteward ?? {}]; return isZh ? `第${mt.tenureGeneration}任 · 走廊按时 ${cr.on_time ?? 0} / 宽限补齐 ${cr.grace_cured ?? 0} / 风暴豁免 ${cr.storm_exempt ?? 0} / 缺口违约 ${cr.shortfall ?? 0} · 先驱消费 ${fu.pioneer_windows ?? 0} / 蓝图共创 ${fu.blueprint_editions ?? 0} · 信标补给 ${cs.beacon_resupplies ?? 0} / 微仓护航 ${cs.depot_escorts ?? 0} / 灾后抢修 ${cs.post_storm_repairs ?? 0}` : `Tenure #${mt.tenureGeneration} · Corridor On-Time ${cr.on_time ?? 0} / Grace ${cr.grace_cured ?? 0} / Storm-Exempt ${cr.storm_exempt ?? 0} / Shortfall ${cr.shortfall ?? 0} · Pioneer ${fu.pioneer_windows ?? 0} / Blueprints ${fu.blueprint_editions ?? 0} · Beacon ${cs.beacon_resupplies ?? 0} / Depot Escort ${cs.depot_escorts ?? 0} / Post-Storm Repair ${cs.post_storm_repairs ?? 0}`; };
export function Phase4Wave2VeteranCorridorCard(props) {
  const zh = () => String(typeof props.locale === "function" ? props.locale() : props.locale || "en").toLowerCase().startsWith("zh");
  const [downloadUrl, setDownloadUrl] = createSignal(null);
  const triggerLocalDownload = (seed) => {
    try {
      const url = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(buildLocalChroniclePostcardExport(seed).svgText)}`;
      setDownloadUrl(url);
      if (typeof document !== "undefined") {
        const a = Object.assign(document.createElement("a"), { href: url, download: "oasis7-chronicle-card.svg" });
        a.style.display = "none"; document.body?.appendChild(a); a.click(); a.remove();
      }
    } catch { setDownloadUrl(null); }
  };
  return (
    <Show when={props.surface}>{(v) => (
      <section class="card" data-testid="phase4-wave2-veteran-corridor-card">
        <Show when={v().tacticalDigest}>{(td) => (<>
          <Show when={td().unknownCount > 0}><div class="badge-row" data-testid="phase4-wave2-prior-unknown-banner"><span class="badge badge--warn">{zh() ? `未决请求待对账 (${td().unknownCount})` : `PriorOutcomeUnknown Pending Reconciliation (${td().unknownCount})`}</span></div></Show>
          <Show when={td().pinnedDilemmas.length > 0}><div class="badge-row" data-testid="phase4-wave2-pinned-dilemmas"><For each={td().pinnedDilemmas}>{(p) => <span class="badge badge--warn">{`${p.headline}${p.deadline_tick != null ? ` (#${p.deadline_tick})` : ""}`}</span>}</For></div></Show>
          <Show when={td().activeCountdowns.length > 0}><div class="badge-row" data-testid="phase4-wave2-active-countdowns"><For each={td().activeCountdowns}>{(w) => <span class="badge">{zh() ? `${w.kind} · ${w.subject_id} 剩余 ${w.remaining_ticks}` : `${w.kind} · ${w.subject_id} (${w.remaining_ticks}t)`}</span>}</For></div></Show>
          <Show when={td().recentTriplets.length > 0}><div class="feedback-detail" data-testid="phase4-wave2-recent-triplets"><For each={td().recentTriplets}>{(r) => <div>{`${r.action_label} → ${r.outcome_label} · ${r.impact_label}`}</div>}</For></div></Show>
        </>)}</Show>
        <div class="badge-row"><span class="badge badge--accent">{zh() ? "老兵教条 · 快速走廊 · 三轨实绩" : "Veteran Doctrines · Fast Corridor · 3-Track Merit"}</span><Show when={v().corridor}>{(c) => <span class="badge badge--good" data-testid="phase4-wave2-corridor-badge">{`${c().corridor_id} (${c().checkpoints_closed}/${c().checkpoints_total})`}</span>}</Show></div>
        <Show when={v().doctrines.length > 0}><div class="badge-row" data-testid="phase4-wave2-doctrine-list"><For each={v().doctrines}>{(d) => <span class="badge">{`#${d.slot} ${d.kind}${d.pinned ? " ★" : ""} [${d.state}]`}</span>}</For></div></Show>
        <Show when={v().meritTracks}>{(m) => <div class="feedback-detail" data-testid="phase4-wave2-merit-tracks">{fmtMerit(m(), zh())}</div>}</Show>
        <Show when={v().chronicleSeed}>{(seed) => (<div class="badge-row"><button type="button" class="btn btn--compact" data-testid="phase4-wave2-chronicle-export-btn" onClick={() => triggerLocalDownload(seed())}>{zh() ? "本地脱敏导出编年史明信片" : "Export Local Redacted Chronicle Card"}</button><Show when={downloadUrl()}>{(u) => <a class="badge badge--good" href={u()} download="oasis7-chronicle-card.svg" data-testid="phase4-wave2-chronicle-download">{zh() ? "点击保存本地明信片" : "Save Local Postcard"}</a>}</Show></div>)}</Show>
      </section>
    )}</Show>
  );
}
