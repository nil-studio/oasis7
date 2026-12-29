// Optional email and recovery use the v2 authority exclusively. OTPs and pending
// browser ceremony options live only in this surface's memory.
export function renderAccountEmailRecovery(root, { state, account, credentials, capabilities, client, locale, run, render }) {
  const en = String(locale || "").trim().toLowerCase().startsWith("en");
  const t = (zh, enText) => (en ? enText : zh);
  function element(tag, text) { const node = document.createElement(tag); if (text) node.textContent = text; return node; }
  function button(text, action) { const node = element("button", text); node.type = "button";
    node.addEventListener("click", () => run(action)); root.append(node); }
  function field(label, name, type = "text") {
    const wrapper = element("label", label); const input = element("input"); input.type = type;
    input.value = state[name] || ""; input.autocomplete = type === "email" ? "email" : name === "code" ? "one-time-code" : "off";
    if (name === "code") { input.inputMode = "numeric"; input.maxLength = 6; }
    input.addEventListener("input", () => { state[name] = input.value; }); wrapper.append(input); root.append(wrapper);
  }
  function mode(value) { state.mode = value; state.code = ""; render(); }
  if (!account && capabilities.email?.available) button(t("使用邮箱登录", "Sign in with email"), () => mode("login_address"));
  if (account && capabilities.email?.available) button(t("绑定或替换恢复邮箱", "Link or replace recovery email"), () => mode("binding_address"));
  const hasActiveStrongKey = credentials.some((key) => key.state === "active" && ["passkey", "native_key"].includes(key.type));
  const hasActiveEmail = credentials.some((key) => key.state === "active" && key.type === "email");
  if (account && capabilities.email?.available && capabilities.passkey?.available !== false && hasActiveEmail && !hasActiveStrongKey) {
    button(t("验证邮箱并添加首个通行密钥", "Verify email and add first passkey"), async () => { state.otp = await client.upgradeEmailOptions(); mode("upgrade_code"); });
  }
  if (capabilities.email_recovery?.available) {
    button(
      account
        ? t("查看恢复申请", "Check recovery request")
        : t("丢失通行密钥？通过已绑定邮箱恢复", "Lost your passkey? Recover via linked email"),
      () => mode(account ? "recovery_lookup" : "recovery_address"),
    );
  }
  if (["login_address", "binding_address", "recovery_address"].includes(state.mode)) {
    field(t("邮箱", "Email"), "email", "email");
    if (state.mode === "recovery_address") {
      root.append(element("p", t(
        "只能使用此前绑定并满足等待条件的邮箱。恢复不会立即解除已有通行密钥保护。",
        "Only a previously linked email that satisfies the hold period can be used. Recovery does not immediately remove existing passkey protection.",
      )));
      field(t("已有恢复申请编号（可选）", "Existing recovery request ID (optional)"), "recoveryId");
    }
    button(t("发送本次操作验证码", "Send verification code"), async () => {
      const flow = state.mode;
      state.otp = flow === "login_address" ? await client.emailOptions(state.email)
        : flow === "binding_address" ? await client.emailBindingOptions(state.email)
          : await client.recoveryEmailOptions(state.email, state.recoveryId || undefined);
      mode(flow.replace("address", "code"));
    });
  }
  if (["login_code", "binding_code", "recovery_code", "upgrade_code", "completion_code"].includes(state.mode)) {
    root.append(element("p", t(
      "验证码仅用于本次指定操作，两分钟内有效。",
      "This verification code is scoped to this action and expires in 2 minutes.",
    )));
    field(t("验证码", "Verification code"), "code");
    button(
      state.mode === "completion_code"
        ? t("验证邮箱与候选通行密钥，完成恢复", "Verify email and candidate passkey to complete recovery")
        : t("确认本次操作", "Confirm action"),
      async () => {
        const code = state.code; state.code = "";
        if (state.mode === "login_code") await client.emailComplete(state.otp, code);
        else if (state.mode === "binding_code") await client.emailBindingComplete(state.otp, code);
        else if (state.mode === "upgrade_code") await client.upgradeEmailComplete(state.otp, code);
        else if (state.mode === "completion_code") await client.recoveryComplete(state.recovery.recovery_id, state.otp, code);
        else {
          await client.recoveryEligibility(state.otp, code, state.recoveryId || undefined);
          state.otp = null;
          if (state.recoveryId) { state.recovery = await client.recoveryStatus(state.recoveryId); mode("recovery_status"); }
          else mode("recovery_candidate");
          return;
        }
        state.otp = null; mode(null);
      },
    );
  }
  if (state.mode === "recovery_candidate") {
    root.append(element("p", t(
      "创建一个固定的候选通行密钥。它在恢复完成前不能登录原账号；完成时还需再次验证邮箱和此候选密钥。",
      "Create a pinned candidate passkey. It cannot sign in to the original account before recovery completes; completion requires verifying both email and this candidate passkey again.",
    )));
    button(t("创建候选通行密钥并申请恢复", "Create candidate passkey and request recovery"), async () => {
      state.recovery = await client.createRecovery(); state.recoveryId = state.recovery.recovery_id; mode("recovery_status");
      state.recovery = await client.recoveryStatus(state.recoveryId);
    });
  }
  if (state.mode === "recovery_lookup") {
    field(t("恢复申请编号", "Recovery request ID"), "recoveryId");
    button(t("查看此申请", "Inspect request"), async () => { state.recovery = await client.recoveryStatus(state.recoveryId); mode("recovery_status"); });
  }
  if (state.mode === "recovery_status" && state.recovery) {
    const recovery = state.recovery;
    const stateLabel = en
      ? { waiting: "Waiting for hold period", approved: "Approved by original passkey", cancelled: "Cancelled", completed: "Completed" }
      : { waiting: "等待保护期", approved: "原通行密钥已批准", cancelled: "已取消", completed: "已完成" };
    root.append(element("p", t(`恢复申请：${recovery.recovery_id}`, `Recovery request: ${recovery.recovery_id}`)));
    root.append(element("p", t(
      `状态：${stateLabel[recovery.state] || "状态待核对"}`,
      `Status: ${stateLabel[recovery.state] || "Pending verification"}`,
    )));
    const dateLocale = en ? "en-US" : "zh-CN";
    if (recovery.not_before) root.append(element("p", t(
      `最早可完成时间：${new Date(recovery.not_before).toLocaleString(dateLocale)}`,
      `Earliest completion time: ${new Date(recovery.not_before).toLocaleString(dateLocale)}`,
    )));
    if (recovery.expires_at) root.append(element("p", t(
      `申请到期时间：${new Date(recovery.expires_at).toLocaleString(dateLocale)}`,
      `Expires at: ${new Date(recovery.expires_at).toLocaleString(dateLocale)}`,
    )));
    if (recovery.candidate_digest) root.append(element("p", t(
      `固定候选：${recovery.candidate_digest}`,
      `Pinned candidate: ${recovery.candidate_digest}`,
    )));
    button(t("刷新申请状态", "Refresh request status"), async () => { state.recovery = await client.recoveryStatus(recovery.recovery_id); });
    if (["waiting", "approved"].includes(recovery.state)) {
      button(t("取消此固定候选的恢复申请", "Cancel recovery for this pinned candidate"), async () => {
        await client.recoveryDecision(recovery, "cancel", Boolean(account)); state.recovery = await client.recoveryStatus(recovery.recovery_id);
      });
      if (account && hasActiveStrongKey) button(t("用原通行密钥批准此固定候选", "Approve this pinned candidate with original passkey"), async () => {
        await client.recoveryDecision(recovery, "approve", true); state.recovery = await client.recoveryStatus(recovery.recovery_id);
      });
      if (!account) button(t("请求最终验证码并验证候选通行密钥", "Request final code and verify candidate passkey"), async () => {
        state.otp = await client.recoveryCompletionOptions(recovery.recovery_id); mode("completion_code");
      });
    }
  }
  if (state.mode) button(t("关闭此流程", "Close flow"), () => { state.otp = null; state.recovery = null; state.recoveryId = ""; mode(null); });
}
