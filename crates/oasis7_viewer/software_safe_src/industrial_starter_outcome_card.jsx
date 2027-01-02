import { For, Show, createSignal, createUniqueId } from "solid-js";
import { getPhase4MidgameHelpUnit, resolveC10DelegationBridgeModel } from "./viewer_phase4_playability_escort.js";

const STARTER_MATERIAL_LABELS = {
  iron_ingot: ["铁锭", "Iron ingot"],
  iron_ore: ["铁矿石", "Iron ore"],
  carbon_fuel: ["碳燃料", "Carbon fuel"],
  slag: ["炉渣", "Slag"],
  smelter_slag: ["冶炼炉渣", "Smelter slag"],
  copper_ore: ["铜矿石", "Copper ore"],
  copper_wire: ["铜导线", "Copper wire"],
  structural_frame: ["结构框架", "Structural frame"],
  maintenance_part: ["维护备件", "Maintenance part"],
  heat_coil: ["加热线圈", "Heat coil"],
  refractory_brick: ["耐火砖", "Refractory brick"],
  alloy_plate: ["合金板", "Alloy plate"],
  polymer_resin: ["聚合物树脂", "Polymer resin"],
  repair_kit: ["维修组件", "Repair kit"],
};

export function IndustrialStarterOutcomeCard(props) {
  const [c10Skipped, setC10Skipped] = createSignal(false);
  const [c10GuideOpen, setC10GuideOpen] = createSignal(false);
  const c10GuideId = `c10-inline-delegation-guide-${createUniqueId()}`;
  const handleLearnDelegation = () => {
    setC10GuideOpen((v) => !v);
    if (typeof props.onLearnDelegation === "function") {
      props.onLearnDelegation();
      return;
    }
    if (typeof document !== "undefined") {
      const anchor = document.querySelector("[data-preflight-intent-echo], #viewer-focus-command-drawer #agent-chat-message, #viewer-details-panel #agent-chat-message, #agent-chat-message");
      anchor?.scrollIntoView?.({ block: "nearest" });
      document.querySelector("#viewer-focus-command-drawer #agent-chat-message, #viewer-details-panel #agent-chat-message, #agent-chat-message")?.focus?.();
    }
  };
  const localeCode = () => (String(typeof props.locale === "function" ? props.locale() : props.locale || "").toLowerCase().startsWith("zh") ? "zh" : "en");
  const tr = (zh, en) => localeCode() === "zh" ? zh : en;
  const formatMaterialKind = (kind) => {
    const key = String(kind || "").trim();
    const hit = STARTER_MATERIAL_LABELS[key] || STARTER_MATERIAL_LABELS[key.toLowerCase()];
    return hit ? tr(hit[0], hit[1]) : key.replace(/_/g, " ");
  };
  const materials = items => (items || []).map(item => `${formatMaterialKind(item.kind)} × ${item.amount}`).join(" · ");
  const signedRate = rate => rate > 0 ? `+${rate}` : String(rate);
  return <Show when={props.profile}>
    <section class="panel-section" aria-label={tr("首条工业线成果", "Starter industrial outcome")}>
      <h3>{tr("首条工业线成果", "Starter industrial outcome")}</h3>
      <p>{props.profile.profileId} · {tr("版本", "revision")} {props.profile.profileRevision}</p>
      <Show when={props.profile.settled} fallback={<p>{tr("首产物数量与配方用电尚未发布。", "First settled output quantity and recipe power have not been published.")}</p>}>
        {settled => <>
          <p><strong>{tr("已结算产出", "Settled output")}: {materials(settled().produce)}</strong>{Array.isArray(settled().byproducts) && settled().byproducts.length > 0 ? ` · ${tr("已结算副产物", "Settled byproducts")}: ${materials(settled().byproducts)}` : ""}</p>
          <p>{tr("实际投入材料", "Committed input materials")}: {materials(settled().consume)}</p>
          <p>{tr("已结算配方用电需求", "Settled recipe power requirement")}: {settled().powerRequired}</p>
          <p>{tr("接受批次", "Accepted batches")}: {settled().acceptedBatches} · {tr("作业", "job")} {settled().jobId}{settled().settledAt !== null && settled().settledAt !== undefined ? ` · ${tr("步", "tick")} ${settled().settledAt}` : ""}</p>
          <p>{tr("产出归属 Agent", "Output owner Agent")}: {settled().owner}</p>
          <p>{tr("同址后继调拨：可将 site:site-smelter 首炉铁锭以零距离同址直交（0 损耗、0 步到达、免占在途槽）补齐建造账本与 site:site-assembler 首批齿轮排产差额。", "Co-located continuation: bridge settled site:site-smelter iron ingots via zero-distance direct handoff (0 loss, 0 ticks ETA, transit-slot exempt) into the builder ledger or site:site-assembler for Assembler MK1 and first gear runs.")}</p>
          <p>{tr("首产物里程碑已记录（仅产出验证）。稳定运行与交付仍需分别验证。", "First output milestone recorded (production only). Stability and delivery require separate verification.")}</p>
          <Show when={resolveC10DelegationBridgeModel({ firstProductSettled: true, dismissed: c10Skipped(), locale: localeCode() })}>
            {c10 => <aside class="callout" data-testid="c10-delegation-bridge-card">
              <p><strong>{c10().title}</strong>: {c10().body}</p>
              <div class="toolbar">
                <button type="button" class="badge badge--accent" data-testid="c10-learn-btn" aria-expanded={c10GuideOpen() ? "true" : "false"} aria-controls={c10GuideOpen() ? c10GuideId : undefined} onClick={handleLearnDelegation}>{c10().learnActionLabel}</button>
                <button type="button" class="badge" data-testid="c10-skip-btn" onClick={() => setC10Skipped(true)}>{c10().skipActionLabel}</button>
              </div>
              <Show when={c10GuideOpen()}>
                {(() => { const h = getPhase4MidgameHelpUnit("H07", localeCode()); return <p id={c10GuideId} data-testid="c10-inline-delegation-guide"><strong>{h.title}</strong>: {h.lines[0]}</p>; })()}
              </Show>
            </aside>}
          </Show>
        </>}
      </Show>
      <p>{props.profile.candidateAvailable
        ? tr("下一候选：Assembler MK1。具备候选资格，建造仍需满足当前材料、用电与授权条件。", "Next candidate: Assembler MK1. Eligibility is available; construction still requires current materials, power and authority.")
        : tr("Assembler MK1 候选资格尚未满足。", "Assembler MK1 candidate eligibility is not yet available.")}</p>
      <Show when={props.profile.energyLoop}>
        {loop => <div data-testid="owner-energy-loop-summary">
          <p><strong>{tr("工业电力与矿源补给环", "Industrial electricity & mining supply loop")}</strong>: {tr(`工厂归属方电力余额 ${loop().ownerElectricityBalance} · 净发电效率 ${signedRate(loop().netElectricityPerTick)}/步（发电 +${loop().grossGenerationPerTick}/步 − 在产配方耗电 ${loop().activeRecipePowerDemandPerTick}/步）`, `owner Electricity ${loop().ownerElectricityBalance} · net rate ${signedRate(loop().netElectricityPerTick)}/tick (generation +${loop().grossGenerationPerTick}/tick − active recipe demand ${loop().activeRecipePowerDemandPerTick}/tick)`)}</p>
          <p>{tr(`在运电厂 ${loop().activePowerPlantCount} · 缺料停机电厂 ${loop().stalledPowerPlantCount} · 在运矿机 ${loop().activeMinerCount} · ${loop().positiveNetSelfSustaining ? "正净值自持已建立" : "尚未建立正净值自持"}`, `Active plants ${loop().activePowerPlantCount} · stalled plants ${loop().stalledPowerPlantCount} · active miners ${loop().activeMinerCount} · ${loop().positiveNetSelfSustaining ? "positive-net self-sustaining active" : "positive-net self-sustaining not yet active"}`)}</p>
          <p>{tr("三能源域隔离：电厂产出仅入账工厂归属方电力账户，绝不隐式充入机体可行动时长（Agent 待机电池）或 M1 储能模块。", "Three-domain energy separation: power plant output credits only factory-owner Electricity and never implicitly charges Action runway (Agent idle battery) or M1 storage.")}</p>
          <Show when={loop().candidates.length > 0}><p><For each={loop().candidates}>{(item, idx) => <>{idx() > 0 ? " · " : ""}{`${item.displayName} (${item.unlocked ? tr("已解锁", "unlocked") : tr("需首产物后解锁", "unlocks after first product")}, ${tr("建厂电耗", "build power")} ${item.constructionElectricityCost}${item.generationPerTick ? `, +${item.generationPerTick}/${tr("步", "tick")}` : ""})`}</>}</For></p></Show>
        </div>}
      </Show>
    </section>
  </Show>;
}
