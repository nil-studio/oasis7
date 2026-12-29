import { createOwnerSetupClient, custodyCapability } from "./viewer_custody_owner_setup_client.js";
const noticesZh = {
  custody_session_changed: "账号已经变化，原页面的迟到结果已丢弃；已发操作须由原账号核清。",
  custody_outcome_unknown: "结果未知。请核对或显式重送同一原件，不要创建新的批准。",
  custody_authenticator_cancelled: "已停止本地通行密钥交互；服务端挑战没有被撤销，请等待原期限或由原账号核清。",
  custody_cancelled_not_expired: "原挑战尚未到期，不能丢弃；请等待已显示的挑战期限后再操作。",
  custody_clock_invalid: "当前浏览器时间不可用于核对期限；原件仍保留，没有发送新请求。",
  custody_original_pending: "本页仍保留原操作，不能创建另一份批准。",
  custody_request_rejected: "请求被拒绝。请核对当前账号、范围和期限，不自动重做强认证。",
};
const noticesEn = {
  custody_session_changed: "Account changed; late results from the previous view were discarded. Dispatched actions must be reconciled by the original account.",
  custody_outcome_unknown: "Outcome unknown. Verify or explicitly resend the same original payload instead of creating a new approval.",
  custody_authenticator_cancelled: "Local passkey ceremony stopped; the server challenge was not revoked. Wait for its expiry or reconcile from the original account.",
  custody_cancelled_not_expired: "Original challenge has not expired yet and cannot be discarded. Wait until the shown challenge deadline.",
  custody_clock_invalid: "Browser clock cannot verify expiry safely; the original payload is retained and no new request was sent.",
  custody_original_pending: "This page still holds an original operation and cannot create another approval.",
  custody_request_rejected: "Request rejected. Verify the active account, scope, and deadline; strong authentication is not retried automatically.",
};
export function createOwnerSetupPanel({ client, browserPasskeyOptions, serializePasskey, locale } = {}) {
  client ||= createOwnerSetupClient({ browserPasskeyOptions, serializePasskey });
  let root = null, active = false, busy = false, page = null, notice = "", noticeBuilder = null, goal = "", accountKey = null, method = null;
  let capabilitySnapshot = null;
  let currentLocale = locale;
  let uiGeneration = 0;
  const isEn = () => String(currentLocale || "").trim().toLowerCase().startsWith("en");
  const t = (zh, en) => (isEn() ? en : zh);
  const formatDeadlineMillis = (raw) => {
    try {
      const ms = BigInt(raw);
      if (ms >= 0n && ms <= 8640000000000000n) return `${new Date(Number(ms)).toISOString()} (${raw})`;
    } catch { /* Fall back to lossless raw string for u64 values outside Date bounds. */ }
    return String(raw);
  };
  const noticeForCode = (code, status) => {
    if (code === "custody_request_rejected") {
      if (status === 401) {
        return t(
          "登录会话已过期或失效（HTTP 401）。请重新使用通行密钥登录后再核对或重新准备，不会自动重做强认证。",
          "Sign-in session expired or became invalid (HTTP 401). Re-authenticate with a passkey before verifying or preparing again.",
        );
      }
      if (status === 403) {
        return t(
          "请求被权限、安全校验（CSRF）或页面来源拒绝（HTTP 403）。请刷新会话状态并核对当前账号与来源。",
          "Request rejected by permission, CSRF check, or page origin (HTTP 403). Refresh session status and verify the active account and origin.",
        );
      }
      const base = isEn() ? noticesEn.custody_request_rejected : noticesZh.custody_request_rejected;
      return Number.isInteger(status) ? `${base} [HTTP ${status}]` : base;
    }
    return (isEn() ? noticesEn[code] : noticesZh[code]) || t(
      "未完成该阶段。请核对当前账号与已冻结原件，不会自动批准或继续。",
      "Stage incomplete. Verify the current account and frozen original payload; approval will not proceed automatically.",
    );
  };
  const setNotice = (builder) => { noticeBuilder = builder; notice = builder ? builder() : ""; };
  const el = (tag, text) => { const node = document.createElement(tag); if (text !== undefined) node.textContent = text; if (["p", "dd"].includes(tag)) node.style.overflowWrap = "anywhere"; return node; };
  function clear() { uiGeneration += 1; client.clear(); page = null; goal = ""; setNotice(null); busy = false; active = false; accountKey = null; capabilitySnapshot = null; }
  function update(account, authentication, capability) {
    const key = account?.account_id || null;
    const nextCapabilitySnapshot = custodyCapability(capability) ? JSON.stringify(capability) : null;
    if (key !== accountKey || authentication?.method !== method || (capabilitySnapshot !== null && nextCapabilitySnapshot !== capabilitySnapshot)) {
      clear();
      accountKey = key;
    } else {
      accountKey = key;
    }
    capabilitySnapshot = nextCapabilitySnapshot;
    method = authentication?.method || null;
    active = client.setSession(account, authentication, capability);
    if (!custodyCapability(capability)) { active = false; page = null; }
    if (root) render();
  }
  function action(label, work, disabled = false) {
    const button = el("button", label); button.type = "button"; button.disabled = busy || disabled;
    button.addEventListener("click", async () => {
      if (busy || !active) return;
      const revision = uiGeneration; busy = true; setNotice(null); render();
      try { await work(); }
      catch (error) { if (revision === uiGeneration) setNotice(() => noticeForCode(error.code, error.status)); }
      finally { if (revision === uiGeneration) { busy = false; render(); } }
    }); return button;
  }
  function detail(list, name, value) { list.append(el("dt", name), el("dd", String(value))); }
  function renderSummary(summary) {
    const { plan, prepared } = summary;
    root.append(el("h4", t("确认同一份 OwnerSetup V1 原件", "Confirm Identical OwnerSetup V1 Payload")));
    root.append(el("p", t(
      "仅准备与批准：资源引用为空，仅支持 Move business 0；本页不启动任务、不继续执行、不写世界。",
      "Prepare and approve only: resource refs are empty and Move business 0 is enforced; this view never starts tasks, continues execution, or mutates the world.",
    )));
    const list = el("dl"); list.className = "custody-approval-summary";
    const entries = [
      [t("托管账号", "Custody account"), summary.parent.custody_account_id],
      ["Provision", plan.provision_id],
      [t("Setup 操作", "Setup operation"), plan.setup_id],
      [t("私有目标", "Private goal"), plan.goal_content.goal_text],
      ["Owner key", plan.owner_key_ref],
      ["Executor key", plan.executor_key_ref],
      [t("请求 / 传输 / 写入上限", "Request / transport / write limits"), `${plan.request_limit} / ${plan.transport_limit} / ${plan.write_limit}`],
      [t("截止时间", "Deadline"), new Date(Number(plan.deadline)).toISOString()],
      [t("参与者回执摘要", "Participant receipt digest"), plan.participant_receipt_digest],
      [t("Bootstrap 版本", "Bootstrap version"), plan.bootstrap_config_version],
      ["Create ID", plan.create_operation_id],
      ["Prepare ID", plan.prepare_operation_id],
      ["Publish ID", plan.publish_operation_id],
      ["Delegation ID", plan.delegation_operation_id],
      ["Bind ID", plan.bind_operation_id],
      ["Executor ID", plan.executor_id],
      [t("Executor 公钥", "Executor public key"), plan.executor_public_key],
      ["Delegation generation / nonce", `${plan.delegation_generation} / ${plan.delegation_nonce}`],
    ];
    for (const [name, value] of entries) detail(list, name, value);
    for (const [name, value] of Object.entries(plan.world_identity)) detail(list, `World ${name}`, value);
    if (prepared) {
      for (const [name, value] of Object.entries(prepared.context)) detail(list, `${t("批准", "Approval")} ${name}`, value);
      detail(list, "Rust intent kind", prepared.intent.kind); detail(list, "Rust plan digest", prepared.intent.setup_plan_digest);
      detail(list, t("批准请求 ID", "Approval request ID"), prepared.approval_request_id);
    }
    root.append(list);
    if (summary.state === "prepared") {
      root.append(action(t("确认摘要并使用通行密钥批准", "Confirm summary and approve with passkey"), async () => {
        const result = await client.approve();
        setNotice(() => t(`已保留批准。当前阶段：${result.stage}。本页未继续执行。`, `Approval retained. Current stage: ${result.stage}. Execution was not started here.`));
      }));
      if (typeof client.resetLocal === "function") {
        root.append(action(t("返回父项列表（放弃本页未提交摘要）", "Back to parent list (discard unsubmitted summary)"), async () => {
          await client.resetLocal();
          setNotice(() => t("已清理本页尚未发起通行密钥挑战的准备摘要。", "Cleared the local summary before starting any passkey challenge."));
        }));
      }
    }
    if (summary.completeUnknown || summary.approveUnknown || summary.state === "prepare_unknown") {
      root.append(el("p", t(
        "原请求仍在本页内存中；重送复用确切正文与 IDs，不重生 assertion 或 challenge。",
        "Original request remains in page memory; resending reuses exact body and IDs without regenerating assertions or challenges.",
      )));
      root.append(action(t("显式重送同一原件", "Explicitly resend identical payload"), async () => {
        const result = await client.retry();
        setNotice(() => result?.execution_started === false
          ? t(`原批准已确认：${result.stage}；未继续执行。`, `Original approval confirmed: ${result.stage}; execution not started.`)
          : t("原准备响应已核对，请确认摘要。", "Original prepare response verified; review the summary."));
      }));
    }
    if (summary.approveUnknown) root.append(action(t("核对原 Provision 当前状态", "Check original Provision status"), async () => {
      const result = await client.progress();
      setNotice(() => t(
        `Provision 当前阶段：${result.stage}。此投影不能单独确认原 OwnerSetup 批准，原件继续保留。`,
        `Provision stage: ${result.stage}. This projection alone does not confirm the OwnerSetup approval; the original payload remains retained.`,
      ));
    }));
    if (summary.cancelled) {
      root.append(el("p", isEn() ? noticesEn.custody_authenticator_cancelled : noticesZh.custody_authenticator_cancelled));
      root.append(el("p", t(
        "仅在原挑战到期且从未提交完整批准时，才能显式丢弃本页原件；另行准备必须重新完成通行密钥批准。",
        "Only after the original challenge expires without submitting a full approval can this payload be discarded; preparing again requires a fresh passkey approval.",
      )));
      root.append(el("p", t(`原挑战截止时间：${formatDeadlineMillis(summary.ceremonyExpiresAt)}`, `Original challenge deadline: ${formatDeadlineMillis(summary.ceremonyExpiresAt)}`)));
      root.append(action(t("挑战到期后丢弃未提交原件", "Discard unsubmitted payload after expiry"), async () => {
        await client.discardCancelled();
        setNotice(() => t(
          "已丢弃本页未提交原件；没有撤销服务端挑战或发送新请求。请选择父项另行准备，并重新完成通行密钥批准。",
          "Discarded unsubmitted payload locally without revoking server challenges or sending requests. Select a parent item to prepare again with a fresh passkey approval.",
        ));
      }));
    }
    if (summary.completeUnknown && !summary.approveUnknown && [400, 401, 403, 409, 410].includes(summary.rejectedStatus) && typeof client.resetLocal === "function") {
      root.append(action(t("放弃已被服务端拒绝的批准并重新准备", "Abandon server-rejected approval and prepare again"), async () => {
        await client.resetLocal();
        setNotice(() => t("已清理被服务端明确拒绝的本地批准原件；如需继续，请重新选择父项并发起新的通行密钥批准。", "Cleared the server-rejected local approval payload; select a parent item to prepare a fresh passkey approval."));
      }));
    }
    if (summary.state === "approved") {
      root.append(el("p", t(
        "OwnerSetup 已批准；Execution 仍关闭，本页没有 continue 操作。",
        "OwnerSetup approved; execution remains closed and this view exposes no continue action.",
      )));
      if (typeof client.resetLocal === "function") {
        root.append(action(t("返回父项列表", "Back to parent list"), async () => {
          await client.resetLocal();
        }));
      }
    }
  }
  function render() {
    if (!root) return;
    root.replaceChildren(); root.setAttribute("aria-busy", String(busy)); root.className = "stack custody-owner-setup";
    root.append(el("h3", t("受控 OwnerSetup 准备与批准", "Managed OwnerSetup Preparation & Approval")));
    const status = el("p", notice || t(
      "目录只是本人公共关联，不代表可批准资格；选择后仍会核对实际权限与当前来源。",
      "Directory entries reflect public association only, not approval eligibility; selecting an entry verifies live permissions and origin.",
    ));
    status.setAttribute("role", "status"); root.append(status);
    if (!active) {
      root.append(el("p", method && method !== "webauthn"
        ? t("请使用通行密钥重新登录后操作；当前登录方式不能代签 custody 批准。", "Re-authenticate with a passkey to proceed; the current sign-in method cannot sign custody approvals.")
        : t("当前环境未配置可用的 custody 管理入口。", "Custody management is not configured in this environment.")));
      return;
    }
    const summary = client.summary();
    if (summary) { renderSummary(summary); return; }
    root.append(action(t("加载本人可见父项", "Load visible parent items"), async () => { page = await client.parents(); }));
    if (!page) return;
    if (page.frozen || !page.inventory_complete) {
      root.append(el("p", t("目录已冻结或库存完整性待核清，不能据此创建批准。", "Directory is frozen or inventory completeness is unverified; approvals cannot be created.")));
      return;
    }
    if (!page.items.length) root.append(el("p", t("当前目录没有可显示的父项；没有创建任何业务目录。", "No parent items available in the directory.")));
    const label = el("label", t(
      "本次私有目标（浏览器端仅以内存保存；目标和批准原件将发送所选托管服务端）",
      "Private goal for this setup (kept in browser memory only; goal and approval payload are sent to the selected custody host)",
    ));
    const input = el("textarea"); input.rows = 3; input.style.maxWidth = "100%"; input.maxLength = 3500; input.value = goal; input.disabled = busy;
    input.addEventListener("input", () => { goal = input.value; }); label.append(input); root.append(label);
    for (const parent of page.items) {
      const card = el("div"); card.className = "stack";
      card.append(el("p", `${t("账号", "Account")} ${parent.custody_account_id} · Provision ${parent.provision_id} · ${parent.environment} / ${parent.world_id}`));
      card.append(action(t("为此父项准备批准摘要", "Prepare approval summary for this parent"), async () => { await client.prepare(parent, goal); })); root.append(card);
    }
    if (page.next_after_custody_account_id) root.append(action(t("显式加载下一页", "Load next page"), async () => {
      page = await client.parents(page.next_after_custody_account_id, page.directory_revision);
    }));
  }
  return {
    update,
    clear,
    setLocale(nextLocale) { currentLocale = nextLocale; if (noticeBuilder) notice = noticeBuilder(); render(); },
    renderInto(parent) { if (!root || root.parentElement !== parent) { root?.remove(); root = el("section"); parent.append(root); } render(); },
    dispose() { clear(); root = null; },
  };
}
