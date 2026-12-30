import { For, Show } from "solid-js";

const ORG_TIER_LABELS = {
  t1_covenant_workshop: ["T1 协约工坊", "T1 Covenant Workshop"],
  t2_corridor_syndicate: ["T2 走廊联营社", "T2 Corridor Syndicate"],
  t3_sector_watch: ["T3 星区守望团", "T3 Sector Watch"],
};

export function Phase4Wave3PeacetimeMonumentCard(props) {
  const zh = () => String(typeof props.locale === "function" ? props.locale() : props.locale || "en").toLowerCase().startsWith("zh");
  const tierLabel = (tier) => {
    const pair = ORG_TIER_LABELS[tier];
    return pair ? (zh() ? pair[0] : pair[1]) : null;
  };
  return (
    <Show when={props.surface}>
      {(v) => (
        <section class="card" data-testid="phase4-wave3-peacetime-monument-card">
          <div class="badge-row">
            <span class="badge badge--accent">{zh() ? "和平篇章纪念碑 · 非氪金协作托管" : "Peacetime Chapter Monument · Non-P2W Escrow"}</span>
            <Show when={v().activeSeasonId || v().chapterThemeCode}>
              {() => (
                <span class="badge badge--good" data-testid="phase4-wave3-chapter-badge">
                  {`${[v().activeSeasonId, v().chapterThemeCode].filter(Boolean).join(" · ")}${v().chapterRemainingTicks !== null ? ` (${v().chapterRemainingTicks}t)` : ""}`}
                </span>
              )}
            </Show>
            <Show when={tierLabel(v().viewerOrgTier)}>
              {(lbl) => <span class="badge" data-testid="phase4-wave3-org-tier-badge">{lbl()}</span>}
            </Show>
            <Show when={v().activeSc32Pilot}>
              {(pilot) => <span class="badge" data-testid="phase4-wave3-sc32-pilot-badge">{pilot()}</span>}
            </Show>
            <Show when={v().truncated}>
              <span class="badge badge--warn" data-testid="phase4-wave3-truncated-badge">{zh() ? "摘要已裁剪" : "Truncated"}</span>
            </Show>
          </div>
          <div class="feedback-detail" data-testid="phase4-wave3-escrow-summary">
            {zh()
              ? `本章里程碑 ${v().recordedMilestoneCount} · 归档纪念碑 ${v().archivedMonumentCount} · 结果悬赏 ${v().activeBountyCount} · 风暴互助池 ${v().activeStormPoolCount}`
              : `Chapter Milestones ${v().recordedMilestoneCount} · Archived Monuments ${v().archivedMonumentCount} · Outcome Bounties ${v().activeBountyCount} · Storm Pools ${v().activeStormPoolCount}`}
          </div>
          <Show when={v().featuredPlaques.length > 0}>
            <div class="badge-row" data-testid="phase4-wave3-plaque-list">
              <For each={v().featuredPlaques}>{(p) => <span class="badge">{`${p.label}: ${p.tag}`}</span>}</For>
            </div>
          </Show>
        </section>
      )}
    </Show>
  );
}
