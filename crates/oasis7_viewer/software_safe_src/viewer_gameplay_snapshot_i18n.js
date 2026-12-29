import { normalizeFirstDeliveryPreview } from "./first_delivery_preview_display_model.js";
import { SHARED_GAMEPLAY_I18N_CATALOG } from "./shared_gameplay_i18n_catalog.js";
import { formatLocaleNumber, isZhLocale as isLocaleZh, tr, trPlural } from "./viewer_i18n.js";

const CJK_RE = /[\u3400-\u9fff]/;

export function containsCjkText(value) {
  return CJK_RE.test(String(value || ""));
}

export function matchesViewerLocaleScript(locale, value) {
  const trimmed = String(value || "").trim();
  if (!trimmed) return false;
  return isLocaleZh(locale) ? containsCjkText(trimmed) : !containsCjkText(trimmed);
}

function normalizeToken(value) {
  return String(value || "")
    .trim()
    .toLowerCase()
    .replace(/[\s_.-]+/g, "");
}

const GOAL_BY_ID = SHARED_GAMEPLAY_I18N_CATALOG.goalsById;
const GOAL_KIND_ALIASES = SHARED_GAMEPLAY_I18N_CATALOG.goalKindAliases;
const ACTION_LABELS = SHARED_GAMEPLAY_I18N_CATALOG.actionLabelsById;
const BLOCKER_LABELS = SHARED_GAMEPLAY_I18N_CATALOG.blockerLabels;
const CAUSALITY_LABELS = SHARED_GAMEPLAY_I18N_CATALOG.causalityLabels;

export function lookupSharedGoalCopy({ goalId = null, goalKind = null, blockerKind = null } = {}) {
  if (goalId && GOAL_BY_ID[goalId]) {
    return GOAL_BY_ID[goalId];
  }
  const normalizedKind = normalizeToken(goalKind);
  if (blockerKind === "llm_required" && normalizedKind === "createfirstworldfeedback") {
    return GOAL_BY_ID["first_session_loop.configure_llm_access"] || null;
  }
  if (blockerKind === "runtime_sync_unavailable" && normalizedKind === "createfirstworldfeedback") {
    return GOAL_BY_ID["first_session_loop.recover_runtime_sync"] || null;
  }
  const aliasedGoalId = GOAL_KIND_ALIASES[normalizedKind];
  return (aliasedGoalId && GOAL_BY_ID[aliasedGoalId]) || null;
}

export function localizeSharedBlockerLabel(blockerKind, locale) {
  const key = String(blockerKind || "").trim();
  if (!key) return null;
  const pair = BLOCKER_LABELS[key];
  return pair ? tr(locale, pair[0], pair[1]) : key;
}

export function localizeSharedCausalityLabel(causalityKind, locale) {
  const key = String(causalityKind || "").trim();
  if (!key) return null;
  const pair = CAUSALITY_LABELS[key];
  return pair ? tr(locale, pair[0], pair[1]) : null;
}

const KNOWN_PROSE_ZH = new Map([
  ["claim your first agent slot", "认领第一个 Agent 席位"],
  ["recover world snapshot", "恢复世界快照"],
  ["gameplay is blocked until runtime live is running with an initialized llm provider.", "玩法已阻塞，需先以已初始化的模型提供方启动运行时服务。"],
  ["enable --llm and configure a reachable provider before retrying play, step, or gameplay actions.", "请启用 --llm 并配置可达的模型提供方后，再重试推进或执行玩法动作。"],
  ["gameplay requires runtime live server running with --llm", "执行玩法需要运行时服务启用 --llm 模式"],
  ["gameplay requires runtime live server running with --llm.", "执行玩法需要运行时服务启用 --llm 模式。"],
  ["committed runtime sync is unavailable; refresh the snapshot or repair runtime bootstrap first", "已确认运行时同步不可用；请先刷新快照或修复运行时引导流程"],
  ["the first-session loop is blocked because the viewer cannot read a committed runtime world yet.", "首轮循环受阻：观察器暂未读取到已确认的运行时世界快照。"],
  ["you are still in the initial action loop; the first feedback has not been confirmed yet.", "当前仍处于初始动作循环，第一条世界反馈尚未确认。"],
  ["request a snapshot, advance 1 step, then inspect the new delta and events.", "先刷新一次快照并推进 1 步，再查看新的世界变化与事件。"],
  ["stage progress: the first line already produced output, but the current stoppage still blocks resilient production.", "阶段进度：首条产线已有产出，但当前停机仍阻碍持续韧性生产。"],
  ["stage progress: you are in the management phase, but the primary line is blocked.", "阶段进度：已进入经营阶段，但主生产线当前受阻。"],
  ["stage progress: the first line already recovered once; keep it producing until the first expansion tradeoff is justified.", "阶段进度：首条产线已完成一次恢复；继续稳定产出以解锁首次扩张取舍。"],
  ["advance again and decide whether the next gain should come from more throughput, stronger inputs, or wider logistics reach.", "继续推进，并决定下一步优先提升产能吞吐、上游原料保障还是物流覆盖。"],
  ["stage progress: the first line produced output, but it still needs one clean recovery beat before expansion becomes the right call.", "阶段进度：首条产线已有产出，但在扩张前还需验证一次顺畅的停机恢复节拍。"],
  ["keep advancing until the line recovers from the next stoppage and proves it can resume without manual babysitting.", "继续推进，验证产线能否在下次中断后自主恢复运转。"],
  ["stage progress: the first output exists; now harden the line until it survives its first real stoppage or exposes a repeatable recovery loop.", "阶段进度：首次产出已达成；继续巩固产线直至能经受中断或建立可重复恢复循环。"],
  ["advance 1-2 more times and watch whether the line stays stable, stalls, or recovers into repeatable output.", "再推进 1–2 步，观察产线是保持稳定、发生停滞还是恢复为可持续产出。"],
  ["stage progress: bootstrap is complete and the first expansion tradeoff is now unlocked.", "阶段进度：冷启动阶段已完成，首次扩张取舍已解锁。"],
  ["advance again and commit to one tradeoff: add capacity, protect upstream inputs, or widen distribution coverage.", "继续推进并选定一项扩张方向：扩充产能、稳固上游原料或扩大配送覆盖。"],
  ["tradeoffs unlocked: throughput expansion / input resilience / logistics reach", "已解锁扩张方向：产能扩充 / 原料韧性 / 物流覆盖"],
  ["stage progress: your stable production and subsequent completed work now support wider mid-loop choices.", "阶段进度：稳定生产与已完成的后续作业已支撑开启中期专业化选择。"],
  ["keep advancing through a local specialization that strengthens a useful regional service or supply route.", "继续推进区域专业化路线，强化关键区域服务或补给通道。"],
  ["branches unlocked: local conversion specialist / regional service specialist / regional supply specialization", "已解锁专业化分支：本地转化专精 / 区域服务专精 / 区域补给专精"],
  ["stage progress: the first line is running; now watch for output and stoppage reasons.", "阶段进度：首条产线正在运转；关注后续产出与潜在停机原因。"],
  ["advance 1-2 more times and watch for output, recovery, or blocker feedback.", "再推进 1–2 步，关注产出、恢复或阻塞回执。"],
  ["stage progress: the factory is ready; one visible production push remains.", "阶段进度：工厂已就绪，还差一次可见的生产推进。"],
  ["keep advancing until the factory starts a recipe, yields output, or returns a blocker.", "继续推进，直到工厂启动配方生产、产出成品或返回阻塞原因。"],
  ["stage progress: base resources are moving; now convert them into the first sustainable capability.", "阶段进度：基础资源已开始流转，接下来将其转化为第一项可持续能力。"],
  ["keep harvesting, refining, building, or starting the first recipe until stable output appears.", "持续采集、冶炼、建造或启动首个配方，直到出现稳定产出。"],
  ["stage progress: you have moved from 'can operate' into the start of 'can manage'.", "阶段进度：已从“能够操作”迈入“开始经营”阶段。"],
  ["advance 2-3 more times and prioritize the first output, the first stable line, or one clear recovery signal.", "再推进 2–3 步，优先达成首次产出、首条稳定产线或一次明确的恢复信号。"],
  ["restore energy first, then advance again to verify recovery.", "请先恢复供电，再推进世界以确认产线恢复。"],
  ["replenish upstream materials, then advance again to confirm the line resumes.", "请先补充上游原料，再推进世界以确认产线恢复运转。"],
  ["repair the transport path or re-route the ledger flow before stepping again.", "再次推进前，请先修复运输路径或重新规划物料流向。"],
  ["inspect the blocker details, recover the line, then advance again to confirm progress.", "请先查看阻塞详情并恢复产线，再推进世界确认进展。"],
  ["use claim_first_agent if it is available; otherwise request a fresh snapshot and repair runtime bootstrap only if the claim action is missing.", "若“认领第一个 Agent”可用请直接提交认领；仅在缺少认领入口时刷新快照或检查运行时引导流程。"],
  ["the latest goal-affecting command is accepted and waiting for committed world progress", "最新一条目标相关指令已受理，正在等待已确认的世界推进结果"],
  ["the latest goal-affecting request was rejected before execution", "最新一条目标相关请求在执行前被拒绝"],
  ["latest command did not create forward progress", "最近一条指令尚未产生正向推进结果"],
  ["claim starter oc before using llm/agent chat for this agent", "为该 Agent 发送对话前，请先领取初始 OC"],
  ["reprioritize requires an llm-capable agent with prompt-control support", "重设短期目标需要支持提示词控制的模型驱动 Agent"],
  ["candidate_rationale_missing", "候选 Agent 评估依据暂缺，请先等待数据或补足预算"],
  ["original request outcome unknown; waiting for its authoritative result", "原请求执行结果待确认；正在等待权威结果"],
  ["compare the first delivery before committing.", "选定路线前，请先比较首单交付内容。"],
  ["compare the published consequences before committing.", "选定路线前，请先比较已发布的后续影响。"],
  ["deepen the smelter line", "深化冶炼产线"],
  ["convert the stable line into higher-tier alloy output.", "将稳定产线升级为高阶合金产出。"],
  ["convert the stable line into alloy output", "将稳定产线转化为合金产出"],
  ["the next beat shifts from basic throughput to advanced inputs.", "下一阶段重心将从基础吞吐转向高阶原料供给。"],
  ["invest the stable smelter time and inputs in alloy production.", "将稳定的冶炼工时与原料投入合金生产。"],
  ["manage the new advanced-input supply pressure as alloy throughput grows.", "随着合金产能提升，统筹管理新增的高阶原料补给压力。"],
  ["consumes line time that could have supplied basic materials.", "会占用原本可用于供应基础材料的产线工时。"],
  ["consumes the current smelter slot", "会占用当前冶炼槽位"],
  ["return to turn the alloy output into the next production upgrade.", "下次回访将合金产出投入下一阶段产线升级。"],
  ["return to choose the next advanced recipe", "下次回访选择下一项高阶配方"],
  ["open a second production line", "开辟第二条生产线"],
  ["add the assembler capability and widen the real recipe surface.", "新增装配机能力，拓宽可用工业配方范围。"],
  ["the next beat becomes coordinating two complementary factories.", "下一阶段将转向协同调度两座互补工厂。"],
  ["commit materials to install the assembler for the established production line.", "投入建材为现有产线加装一型装配机。"],
  ["coordinate the smelter and assembler queues to sustain complementary recipes.", "协同冶炼炉与装配机队列，维持互补配方持续运转。"],
  ["commits construction materials before the new line produces value.", "在新产线产生收益前需先行锁定建造材料。"],
  ["return to choose and run the assembler's first recipe.", "下次回访选择并启动装配机的首个配方。"],
  ["produce a module rack", "制造模块机架"],
  ["create a durable component for the local specialist production route.", "为本地专精生产路线制造耐用模块组件。"],
  ["the next beat shifts toward assembling durable industrial modules.", "下一阶段将转向组装耐用工业模块。"],
  ["allocate advanced assembler inputs to complete a durable module rack.", "调配高阶装配原料，完成一件耐用模块机架。"],
  ["use the finished rack to prepare the next factory-core production run.", "使用完工的机架筹备下一轮工厂核心排产。"],
  ["uses advanced assembler inputs and occupies the current recipe slot.", "消耗高阶装配原料并占用当前配方执行槽位。"],
  ["return to connect the module rack to a factory-core production run.", "下次回访将模块机架接入工厂核心生产批次。"],
  ["produce a factory core", "制造工厂核心"],
  ["create infrastructure output from the mature assembler line.", "利用成熟装配产线制造基础设施核心组件。"],
  ["the next beat shifts toward deploying another industrial capability.", "下一阶段将转向部署新的工业生产能力。"],
  ["consume the module rack and alloy plate to finish the factory core.", "消耗模块机架与合金板完成工厂核心组装。"],
  ["inspect the completed core and choose whether to sustain this advanced production route or pursue another available route.", "验收完工的工厂核心，并决定继续维持高阶生产路线或转向其他可用分支。"],
  ["consumes a module rack and alloy plate before yielding the core.", "在产出核心前需先行消耗模块机架与合金板。"],
  ["return to decide where the new factory core creates the most leverage.", "下次回访决定将新工厂核心投向最具增益的环节。"],
  ["sustain alloy throughput", "维持合金稳定产出"],
  ["produce another alloy plate through the mature smelter line.", "通过成熟冶炼产线继续产出一批合金板。"],
  ["the next beat keeps advanced assembler inputs supplied while other routes unlock.", "下一阶段在解锁其他路线的同时保持高阶装配原料不断供。"],
  ["reserve the smelter queue and iron inputs for another alloy plate.", "预留冶炼队列与铁材输入以继续生产合金板。"],
  ["use the renewed alloy supply to choose among the next advanced recipes.", "利用补充的合金库存选择下一项高阶配方。"],
  ["uses the smelter queue and iron inputs before the next advanced recipe can run.", "在下一项高阶配方启动前会占用冶炼队列与铁材输入。"],
  ["return to inspect the alloy output and choose the next advanced recipe.", "下次回访验收合金产出并选择下一项高阶配方。"],
  ["regional fabricators need a dependable alloy input for advanced components.", "区域制造设施需要稳定的合金原料以生产高阶构件。"],
  ["regional fabricators need dependable alloy plates", "区域制造设施需要稳定的合金板供给"],
  ["two alloy plates from the first smelter batch.", "首批冶炼产出 2 块合金板。"],
  ["two alloy plates from the first smelter batch", "首批冶炼产出 2 块合金板"],
  ["after one smelter run completes.", "一轮冶炼批次完成后生效。"],
  ["after one smelter run completes", "一轮冶炼批次完成后生效"],
  ["return with the alloy plates to choose an assembler route or sustain local throughput.", "带着合金板回访，选择装配路线或继续巩固本地吞吐。"],
  ["return with the alloy plates to choose the next advanced recipe.", "带着合金板回访并选择下一项高阶配方。"],
  ["return to fulfill the next regional alloy order", "下次回访履约下一笔区域合金订单"],
  ["nearby operators need a second production capability for finished components.", "周边作业急需第二条成品构件生产能力。"],
  ["a functioning assembler line ready for its first component recipe.", "一条可随时投入首个构件配方的装配机产线。"],
  ["after the assembler construction completes.", "装配机建造完工后生效。"],
  ["return to choose and run the assembler's first component recipe.", "下次回访选择并启动装配机的首个构件配方。"],
  ["regional operators need durable module hardware for the next industrial capability.", "区域作业需要耐用的模块硬件来支撑下一项工业能力。"],
  ["one module rack from the first assembler batch.", "首批装配产出 1 件模块机架。"],
  ["after one assembler run completes.", "一轮装配批次完成后生效。"],
  ["return with the module rack to prepare a factory-core production run.", "带着模块机架回访，筹备工厂核心排产。"],
  ["regional operators need a factory core to add another industrial capability.", "区域作业需要一枚工厂核心来扩建新的工业能力。"],
  ["one factory core from the first assembler batch.", "首批装配产出 1 枚工厂核心。"],
  ["return with the factory core to decide where the added capacity creates leverage.", "带着工厂核心回访，决定新增产能的最佳投放方向。"],
  ["scale alloy throughput", "扩充合金产能吞吐"],
  ["adds a second alloy production lane", "新增第二条合金生产通道"],
  ["the next expansion starts with spare capacity", "下一轮扩张从富余产能起步"],
  ["new throughput requires a steadier structural-frame supply", "更高吞吐需要更稳定的结构框架供给"],
  ["consumes the current structural-frame reserve", "消耗当前结构框架储备"],
  ["return to route the first bulk alloy order", "下次回访调度首笔批量合金订单"],
  ["serve a regional alloy need", "满足区域合金需求"],
  ["open a resilient specialist route", "开辟高韧性专精路线"],
]);

function readFiniteNumber(value) {
  if (value === null || value === undefined || value === "") return null;
  const numeric = typeof value === "number" ? value : Number(value);
  return Number.isFinite(numeric) ? numeric : null;
}

const STRUCTURED_GAMEPLAY_REASON_CODES = {
  agent_already_exists: {
    label: ["目标 Agent 已存在", "Agent Already Exists"],
    message: [
      "目标 Agent ID 已存在，无法重复注册；请改用正式参与者入场获取独立 Agent 或恢复已有绑定。",
      "Target Agent ID already exists and cannot be registered again; use canonical participant entry to obtain an independent Agent or recover your existing binding.",
    ],
    hint: [
      "请前往正式参与者入口核对账号身份：新账号将获取独立 participant:<id>，已有账号将恢复原绑定。",
      "Open the canonical participant entry to verify your account identity: new accounts obtain an independent participant:<id> and returning accounts recover their existing binding.",
    ],
  },
  participant_entry_required: {
    label: ["需要参与者入场", "Participant Entry Required"],
    message: [
      "当前世界要求先完成正式参与者入场或权威归属恢复，才能控制个人 Agent。",
      "This world requires canonical participant entry or authoritative ownership recovery before controlling a personal Agent.",
    ],
    hint: [
      "请在正式参与者入口完成入场登记或归属恢复，不要提交旧的 starter-agent-0 首次认领。",
      "Complete participant admission or ownership recovery in the canonical participant entry instead of submitting a legacy starter-agent-0 claim.",
    ],
  },
  world_service_intent_expired: {
    label: ["意图已过期", "Intent Expired"],
    message: [
      "WorldService 意图已过期，未在有效期内提交生效。",
      "WorldService intent expired before commit.",
    ],
    hint: [
      "请先刷新世界快照核对当前状态与可用动作，切勿把未知结果的请求当作新请求直接重发。",
      "Refresh the world snapshot to verify current state and available actions; never resend an unknown request as a fresh action.",
    ],
  },
  insufficient_resource: {
    label: ["资源不足", "Insufficient Resource"],
    message: [
      "当前可用资源不足，无法完成该玩法动作。",
      "Insufficient resources available to complete this gameplay action.",
    ],
    hint: [
      "请先补充所需资源或调整动作规模，刷新快照后再试。",
      "Replenish the required resources or adjust the action scope, then refresh the snapshot before retrying.",
    ],
  },
  factory_not_found: {
    label: ["设施不存在", "Factory Not Found"],
    message: [
      "目标设施在权威世界状态中不存在或尚未同步。",
      "The target factory does not exist in the authoritative world state or has not synced yet.",
    ],
    hint: [
      "请刷新世界快照核对当前设施列表与归属状态，再选择可用设施。",
      "Refresh the world snapshot to verify available factories and ownership before selecting a target.",
    ],
  },
  invalid_amount: {
    label: ["数量无效", "Invalid Amount"],
    message: [
      "提交的数量参数无效或超出允许范围。",
      "The submitted amount is invalid or out of the allowed range.",
    ],
    hint: [
      "请检查动作数量参数（需为有效的正数且在允许范围内）后重新提交。",
      "Verify that the action amount is a valid positive value within the allowed range before retrying.",
    ],
  },
  action_rejected: {
    label: ["动作被拒绝", "Action Rejected"],
    message: [
      "该玩法动作在执行前被权威运行时拒绝。",
      "This gameplay action was rejected by the authoritative runtime before execution.",
    ],
    hint: [
      "请核对原请求关联信息、目标归属与刷新后的可用动作，再决定下一步。",
      "Review the correlated request details, target ownership, and refreshed available actions before taking the next step.",
    ],
  },
};

export function normalizeStructuredGameplayCode(value) {
  const raw = String(value || "").trim();
  if (!raw) return null;
  const lower = raw.toLowerCase();
  if (STRUCTURED_GAMEPLAY_REASON_CODES[lower]) return lower;
  const compact = lower.replace(/[\s_.-]+/g, "");
  if (compact.includes("agentalreadyexists") || lower.includes("agent_already_exists") || lower.includes("agent already exists")) {
    return "agent_already_exists";
  }
  if (compact.includes("participantentryrequired") || lower.includes("participant_entry_required")) {
    return "participant_entry_required";
  }
  if (compact.includes("worldserviceintentexpired") || lower.includes("world_service_intent_expired") || lower.includes("intent_expired") || lower.includes("intent expired")) {
    return "world_service_intent_expired";
  }
  if ((compact.includes("insufficientresource") || lower.includes("insufficient_resource") || lower.includes("insufficient resource")) && !lower.includes("electricity") && !compact.includes("electricity")) {
    return "insufficient_resource";
  }
  if (compact.includes("factorynotfound") || lower.includes("factory_not_found") || lower.includes("factory not found")) {
    return "factory_not_found";
  }
  if (compact.includes("invalidamount") || lower.includes("invalid_amount") || lower.includes("invalid amount")) {
    return "invalid_amount";
  }
  if (lower === "action_rejected" || compact === "actionrejected") {
    return "action_rejected";
  }
  return null;
}

export function localizeStructuredGameplayReason(codeOrText, locale, fallbackText = null) {
  const code = normalizeStructuredGameplayCode(codeOrText) || normalizeStructuredGameplayCode(fallbackText);
  if (!code) return null;
  const entry = STRUCTURED_GAMEPLAY_REASON_CODES[code];
  if (!entry) return null;
  return {
    code,
    label: tr(locale, entry.label[0], entry.label[1]),
    message: tr(locale, entry.message[0], entry.message[1]),
    hint: tr(locale, entry.hint[0], entry.hint[1]),
  };
}

export function formatStructuredGameplayMessage(locale, payload, fallbackText = null) {
  if (payload && typeof payload === "object" && !Array.isArray(payload)) {
    const code = String(payload.code || payload.messageCode || payload.message_code || "").trim();
    const params = (payload.params && typeof payload.params === "object") ? payload.params : payload;

    const structuredReason = localizeStructuredGameplayReason(code, locale, fallbackText ?? payload.reason ?? payload.message ?? null);
    if (structuredReason) {
      return structuredReason.message;
    }

    switch (code) {
      case "electricity_shortage": {
        const need = formatLocaleNumber(locale, params.need);
        const have = formatLocaleNumber(locale, params.have);
        return tr(
          locale,
          `电力不足：需要 ${need}，当前可用 ${have}`,
          `Insufficient electricity: need ${need}, have ${have}`,
        );
      }
      case "factory_owner_electricity_shortage": {
        const need = formatLocaleNumber(locale, params.need);
        const have = formatLocaleNumber(locale, params.have);
        return tr(
          locale,
          `工厂归属 Agent 电力不足：需要 ${need}，当前可用 ${have}；排产前请先补充电力`,
          `Insufficient factory-owner electricity: need ${need}, have ${have}; replenish electricity before scheduling this run`,
        );
      }
      case "ledger_material_shortage": {
        const material = String(params.material ?? params.resource ?? "material").trim();
        const ledger = String(params.ledger ?? params.ledgerId ?? "default").trim();
        const need = formatLocaleNumber(locale, params.need);
        const have = formatLocaleNumber(locale, params.have);
        return tr(
          locale,
          `账本 ${ledger} 中 ${material} 不足：需要 ${need}，当前可用 ${have}；排产前请先补充原料`,
          `Insufficient ${material} in ${ledger} ledger: need ${need}, have ${have}; replenish materials before scheduling this run`,
        );
      }
      case "factory_no_free_slot": {
        const factoryId = String(params.factoryId ?? params.factory_id ?? "factory").trim();
        const activeJobs = formatLocaleNumber(locale, params.activeJobs ?? params.active_jobs ?? 0);
        const recipeSlots = formatLocaleNumber(locale, params.recipeSlots ?? params.recipe_slots ?? 0);
        return tr(
          locale,
          `设施 ${factoryId} 当前无空闲执行槽位；请等待在途配方完成（运行中 ${activeJobs} / 槽位上限 ${recipeSlots}）`,
          `Factory ${factoryId} has no free execution slot; wait for a committed recipe completion (active_jobs=${activeJobs} recipe_slots=${recipeSlots})`,
        );
      }
      case "data_cost_advisory": {
        const cost = formatLocaleNumber(locale, params.estimatedDataCost ?? params.estimated_data_cost ?? params.cost);
        return tr(
          locale,
          `数据消耗预估（模拟器参考，非权威）：${cost}`,
          `Data estimate only (simulator advisory; non-authoritative): ${cost}`,
        );
      }
      case "commissioning_break_even_uses": {
        const uses = readFiniteNumber(
          params.uses ?? params.projectedCommissioningServiceUses ?? params.projected_commissioning_service_uses ?? params.breakEvenUses ?? params.break_even_uses,
        );
        if (uses !== null) {
          return trPlural(locale, uses, {
            zh: "预计完成 # 次服务调用后收回投产成本",
            one: "Projected commissioning break-even after # service use",
            other: "Projected commissioning break-even after # service uses",
          });
        }
        break;
      }
      case "wait_ticks_remaining": {
        const ticks = readFiniteNumber(params.ticks ?? params.waitTicks ?? params.wait_ticks);
        if (ticks !== null) {
          return trPlural(locale, ticks, {
            zh: "预计还需等待 # 个世界时刻",
            one: "Wait # tick before retrying",
            other: "Wait # ticks before retrying",
          });
        }
        break;
      }
      case "goal_blocked_by": {
        const blockerKind = String(params.blockerKind ?? params.blocker_kind ?? "unknown").trim();
        return tr(
          locale,
          `当前目标因 ${blockerKind} 受阻`,
          `Current goal is blocked by ${blockerKind}`,
        );
      }
      default:
        break;
    }

    const breakEvenUses = readFiniteNumber(
      payload.projectedCommissioningServiceUses
        ?? payload.projected_commissioning_service_uses
        ?? payload.breakEvenUses
        ?? payload.break_even_uses,
    );
    if (breakEvenUses !== null) {
      return trPlural(locale, breakEvenUses, {
        zh: "预计完成 # 次服务调用后收回投产成本",
        one: "Projected commissioning break-even after # service use",
        other: "Projected commissioning break-even after # service uses",
      });
    }

    const estimatedDataCost = readFiniteNumber(payload.estimatedDataCost ?? payload.estimated_data_cost);
    if (estimatedDataCost !== null) {
      const formattedCost = formatLocaleNumber(locale, estimatedDataCost);
      return tr(
        locale,
        `数据消耗预估（模拟器参考，非权威）：${formattedCost}`,
        `Data estimate only (simulator advisory; non-authoritative): ${formattedCost}`,
      );
    }

    const waitTicks = readFiniteNumber(payload.waitTicks ?? payload.wait_ticks);
    if (waitTicks !== null) {
      return trPlural(locale, waitTicks, {
        zh: "预计还需等待 # 个世界时刻",
        one: "Wait # tick before retrying",
        other: "Wait # ticks before retrying",
      });
    }

    const candidateText = fallbackText ?? payload.message ?? payload.detail ?? payload.reason ?? null;
    return candidateText != null ? localizeGameplayProseText(candidateText, locale) : null;
  }

  const candidate = fallbackText ?? payload;
  return candidate != null ? localizeGameplayProseText(candidate, locale) : null;
}

export function localizeGameplayProseText(value, locale) {
  if (value && typeof value === "object") {
    return formatStructuredGameplayMessage(locale, value);
  }
  const raw = typeof value === "string" ? value.trim() : "";
  if (!raw) return value ?? null;
  const structuredReason = localizeStructuredGameplayReason(raw, locale);
  if (structuredReason) return structuredReason.message;
  if (matchesViewerLocaleScript(locale, raw)) return raw;
  if (!isLocaleZh(locale)) return raw;

  const exact = KNOWN_PROSE_ZH.get(raw.toLowerCase());
  if (exact) return exact;

  const factoryMatch = raw.match(/^factory=([A-Za-z0-9_.:-]+)$/i);
  if (factoryMatch) return `受阻设施：${factoryMatch[1]}`;

  const blockedByMatch = raw.match(/^current goal is blocked by ([A-Za-z0-9_.:-]+)$/i);
  if (blockedByMatch) return `当前目标因 ${blockedByMatch[1]} 受阻`;

  const emptyWorldMatch = raw.match(/^runtime exposed an empty new-user world with no ([a-z/]+); claim the first agent to start the onboarding flow$/i);
  if (emptyWorldMatch) return `运行时返回了缺少 ${emptyWorldMatch[1]} 的新用户空世界；请先认领第一个 Agent 开启引导流程`;

  const missingSnapMatch = raw.match(/^runtime snapshot is missing ([a-z/]+); refresh snapshot or repair runtime bootstrap first$/i);
  if (missingSnapMatch) return `运行时快照缺少 ${missingSnapMatch[1]}；请先刷新快照或修复运行时引导流程`;

  const elecMatch = raw.match(/^insufficient electricity:\s*need\s+(-?\d+),\s*have\s+(-?\d+)$/i);
  if (elecMatch) return `电力不足：需要 ${elecMatch[1]}，当前可用 ${elecMatch[2]}`;

  const ownerElecMatch = raw.match(/^insufficient factory-owner electricity:\s*need\s+(-?\d+),\s*have\s+(-?\d+);\s*replenish electricity before scheduling this run$/i);
  if (ownerElecMatch) return `工厂归属 Agent 电力不足：需要 ${ownerElecMatch[1]}，当前可用 ${ownerElecMatch[2]}；排产前请先补充电力`;

  const ledgerShortageMatch = raw.match(/^insufficient\s+([A-Za-z0-9_.-]+)\s+in\s+([A-Za-z0-9_:.-]+)\s+ledger:\s*need\s+(-?\d+),\s*have\s+(-?\d+);/i);
  if (ledgerShortageMatch) {
    return `账本 ${ledgerShortageMatch[2]} 中 ${ledgerShortageMatch[1]} 不足：需要 ${ledgerShortageMatch[3]}，当前可用 ${ledgerShortageMatch[4]}；排产前请先补充原料`;
  }

  const noSlotMatch = raw.match(/^factory\s+([A-Za-z0-9_.:-]+)\s+has no free execution slot;\s*wait for a committed recipe completion\s*\(active_jobs=(\d+)\s+recipe_slots=(\d+)\)$/i);
  if (noSlotMatch) {
    return `设施 ${noSlotMatch[1]} 当前无空闲执行槽位；请等待在途配方完成（运行中 ${noSlotMatch[2]} / 槽位上限 ${noSlotMatch[3]}）`;
  }

  const missingFactoryMatch = raw.match(/^factory\s+([A-Za-z0-9_.:-]+)\s+is not present in the committed world;\s*wait for the factory snapshot$/i);
  if (missingFactoryMatch) {
    return `设施 ${missingFactoryMatch[1]} 尚未写入已确认世界快照；请等待工厂同步`;
  }

  return raw;
}

function extractBalancedOuterAdvisory(rawLabel, enBaseLabel) {
  const trimmed = String(rawLabel || "").trim();
  if (!trimmed.endsWith(")")) return null;
  if (enBaseLabel && trimmed.toLowerCase().startsWith(`${enBaseLabel.toLowerCase()} (`)) {
    return trimmed.slice(enBaseLabel.length + 2, -1).trim() || null;
  }
  let depth = 0;
  for (let i = trimmed.length - 1; i >= 0; i -= 1) {
    const ch = trimmed[i];
    if (ch === ")") depth += 1;
    else if (ch === "(") {
      depth -= 1;
      if (depth === 0) {
        return i > 0 ? (trimmed.slice(i + 1, -1).trim() || null) : null;
      }
    }
  }
  return null;
}

function localizeActionAdvisory(advisory, locale) {
  const trimmed = String(advisory || "").trim();
  if (!trimmed || !isLocaleZh(locale)) return trimmed;
  const dataEstMatch = trimmed.match(/^Data estimate only\s*\(simulator advisory;\s*non-authoritative\):\s*(.+)$/i);
  if (dataEstMatch) {
    return `数据消耗预估（模拟器参考，非权威）：${dataEstMatch[1].trim()}`;
  }
  return localizeGameplayProseText(trimmed, locale);
}

export function localizeGameplayActionCopy(action, locale) {
  if (!action || typeof action !== "object") return action;
  const actionId = String(action.actionId || action.action_id || "").trim();
  const rawLabel = typeof action.label === "string" ? action.label.trim() : "";
  let label = action.label || null;

  const structuredAdvisory = (action.advisory && typeof action.advisory === "object")
    ? formatStructuredGameplayMessage(locale, action.advisory)
    : readFiniteNumber(action.estimatedDataCost ?? action.estimated_data_cost) !== null
      ? formatStructuredGameplayMessage(locale, {
        code: "data_cost_advisory",
        params: { estimatedDataCost: action.estimatedDataCost ?? action.estimated_data_cost },
      })
      : null;

  if (rawLabel && matchesViewerLocaleScript(locale, rawLabel) && !structuredAdvisory) {
    label = rawLabel;
  } else if (rawLabel.toLowerCase() === "advance 1 step to create the first world feedback") {
    label = tr(locale, "推进 1 步以创造第一条世界反馈", "Advance 1 step to create the first world feedback");
  } else if (ACTION_LABELS[actionId]) {
    const [zhLabel, enLabel] = ACTION_LABELS[actionId];
    const base = tr(locale, zhLabel, enLabel);
    if (structuredAdvisory) {
      label = isLocaleZh(locale) ? `${base}（${structuredAdvisory}）` : `${base} (${structuredAdvisory})`;
    } else {
      const advisory = extractBalancedOuterAdvisory(rawLabel, enLabel);
      label = advisory
        ? (isLocaleZh(locale) ? `${base}（${localizeActionAdvisory(advisory, locale)}）` : `${base} (${advisory})`)
        : base;
    }
  } else if (actionId.startsWith("m4_site_escrow_beacon:") && isLocaleZh(locale)) {
    const beaconMatch = rawLabel.match(/^post escrow beacon at\s+(.+)$/i);
    label = beaconMatch ? `在 ${beaconMatch[1]} 部署托管信标` : (rawLabel || actionId);
  } else if (!isLocaleZh(locale) && containsCjkText(rawLabel) && actionId) {
    label = actionId;
  }

  const structuredDisabledPayload = action.disabledReasonPayload ?? action.disabled_reason_payload ?? null;
  const disabledReason = structuredDisabledPayload
    ? formatStructuredGameplayMessage(locale, structuredDisabledPayload, action.disabledReason ?? action.disabled_reason ?? null)
    : action.disabledReason
      ? formatStructuredGameplayMessage(locale, action.disabledReason)
      : action.disabledReason;

  return {
    ...action,
    label,
    disabledReason,
  };
}

export function localizeGameplaySnapshotProjection(summary, locale) {
  if (!summary || typeof summary !== "object") return summary;
  const goalEntry = lookupSharedGoalCopy({
    goalId: summary.goalId,
    goalKind: summary.goalKind,
    blockerKind: summary.blockerKind,
  });

  const resolveGoalField = (published, pair) => {
    const trimmed = typeof published === "string" ? published.trim() : "";
    if (trimmed && matchesViewerLocaleScript(locale, trimmed)) return trimmed;
    if (isLocaleZh(locale) && trimmed) {
      const exact = KNOWN_PROSE_ZH.get(trimmed.toLowerCase());
      if (exact) return exact;
    }
    if (pair) return tr(locale, pair[0], pair[1]);
    return published ?? null;
  };

  const goalTitle = resolveGoalField(summary.goalTitle, goalEntry?.title);
  const objective = resolveGoalField(summary.objective, goalEntry?.objective);
  const progressDetail = formatStructuredGameplayMessage(locale, summary.progressDetailPayload ?? summary.progressDetail);
  const blockerDetail = formatStructuredGameplayMessage(locale, summary.blockerDetailPayload ?? summary.blockerDetail);
  const blockerSupplementalDetail = formatStructuredGameplayMessage(locale, summary.blockerSupplementalDetail);
  const narrativeBlockerDetail = formatStructuredGameplayMessage(locale, summary.narrativeBlockerDetail);
  const nextStepHint = formatStructuredGameplayMessage(locale, summary.nextStepHintPayload ?? summary.nextStepHint);
  const narrativeNextStep = formatStructuredGameplayMessage(locale, summary.narrativeNextStep);
  const branchHint = formatStructuredGameplayMessage(locale, summary.branchHint);
  const executionCauseDetail = formatStructuredGameplayMessage(locale, summary.executionCauseDetailPayload ?? summary.executionCauseDetail);
  const resumeNextStep = formatStructuredGameplayMessage(locale, summary.resumeNextStep);
  const resumeAnchor = (() => {
    const raw = typeof summary.resumeAnchor === "string" ? summary.resumeAnchor.trim() : "";
    if (!raw || matchesViewerLocaleScript(locale, raw)) return summary.resumeAnchor;
    if (isLocaleZh(locale) && summary.goalId && goalTitle && raw.endsWith(`(${summary.goalId})`)) {
      return `${goalTitle} (${summary.goalId})`;
    }
    return summary.resumeAnchor;
  })();

  const availableActions = Array.isArray(summary.availableActions)
    ? summary.availableActions.map((action) => localizeGameplayActionCopy(action, locale))
    : summary.availableActions;
  const recommendedAction = summary.recommendedAction
    ? (Array.isArray(availableActions)
      && availableActions.find(
        (action) =>
          action.actionId === summary.recommendedAction.actionId
          && action.executeKind === summary.recommendedAction.executeKind,
      )) || localizeGameplayActionCopy(summary.recommendedAction, locale)
    : null;
  const localizeReceiptPayload = (entry) => {
    if (!entry || typeof entry !== "object") return entry;
    const structured = localizeStructuredGameplayReason(entry.code, locale, entry.reason);
    return {
      ...entry,
      code: entry.code || structured?.code || null,
      codeLabel: structured?.label || null,
      effect: formatStructuredGameplayMessage(locale, entry.effect),
      reason: structured?.message || formatStructuredGameplayMessage(locale, entry.reason),
      hint: entry.hint ? formatStructuredGameplayMessage(locale, entry.hint) : (structured?.hint || null),
    };
  };
  const recentFeedback = summary.recentFeedback ? localizeReceiptPayload(summary.recentFeedback) : null;

  const localizedRecentReceipt = summary.controlProof?.recentReceipt
    ? localizeReceiptPayload(summary.controlProof.recentReceipt)
    : null;
  const controlProof = summary.controlProof
    ? (isLocaleZh(locale)
      ? {
        ...summary.controlProof,
        recentReceipt: localizedRecentReceipt,
        consequence: summary.executionCauseLabel && executionCauseDetail
          ? `${summary.executionCauseLabel}：${executionCauseDetail}`
          : formatStructuredGameplayMessage(locale, summary.controlProof.consequence),
        recovery: recommendedAction?.label || formatStructuredGameplayMessage(locale, summary.controlProof.recovery),
        nextMove: narrativeNextStep || formatStructuredGameplayMessage(locale, summary.controlProof.nextMove),
      }
      : {
        ...summary.controlProof,
        recentReceipt: localizedRecentReceipt,
      })
    : summary.controlProof;

  const branchRecommendations = Array.isArray(summary.branchRecommendations)
    ? summary.branchRecommendations.map((recommendation) => {
      if (!recommendation || typeof recommendation !== "object") return recommendation;
      const rawPreview = recommendation.firstDeliveryPreview || recommendation.first_delivery_preview || null;
      return {
        ...recommendation,
        routeLabel: formatStructuredGameplayMessage(locale, recommendation.routeLabel),
        immediateGain: formatStructuredGameplayMessage(locale, recommendation.immediateGain),
        futureBeatChanged: formatStructuredGameplayMessage(locale, recommendation.futureBeatChanged),
        futureBeats: Array.isArray(recommendation.futureBeats)
          ? recommendation.futureBeats.map((beat) => formatStructuredGameplayMessage(locale, beat))
          : recommendation.futureBeats,
        riskOrLockin: formatStructuredGameplayMessage(locale, recommendation.riskOrLockin),
        nextSessionHook: formatStructuredGameplayMessage(locale, recommendation.nextSessionHook),
        firstDeliveryPreview: rawPreview
          ? normalizeFirstDeliveryPreview(rawPreview, locale, localizeGameplayProseText)
          : null,
      };
    })
    : summary.branchRecommendations;

  return {
    ...summary,
    goalTitle,
    objective,
    progressDetail,
    blockerDetail,
    blockerSupplementalDetail,
    narrativeBlockerDetail,
    nextStepHint,
    narrativeNextStep,
    branchHint,
    executionCauseDetail,
    resumeNextStep,
    resumeAnchor,
    controlProof,
    availableActions,
    recommendedAction,
    recentFeedback,
    branchRecommendations,
  };
}
