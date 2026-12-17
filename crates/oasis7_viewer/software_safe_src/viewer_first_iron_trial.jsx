import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { advanceTrial, choices, clearTrial, freshTrial, inventory, readTrial, storeTrial } from "./viewer_first_iron_trial.js";

import { deviceReady, nextTrialPlan, supportsTrialByok } from "./viewer_trial_agent.js";

export function createTrialFlow() {
  const [page, setPage] = createSignal("welcome");
  const [trial, setTrial] = createSignal(readTrial());
  const [memoryOnly, setMemoryOnly] = createSignal(false);
  const [accountId, setAccountId] = createSignal(null);
  const [saved, setSaved] = createSignal(null);
  const [saveFailed, setSaveFailed] = createSignal(false);
  const [intent, setIntent] = createSignal(null);

  function update(next) {
    setTrial(next);
    setMemoryOnly(!storeTrial(next));
  }
  function open(next, save = false) {
    setIntent(save ? { trial: trial() } : null);
    setSaveFailed(false);
    setPage(next);
  }
  function start(reset = false) {
    if (reset || !trial()) update(freshTrial());
    open("play");
  }
  function accountChanged({ signedIn, accountId: id }) {
    const previous = accountId();
    setAccountId(signedIn ? id : null);
    setSaved(signedIn && id ? readTrial(id) : null);
    if (previous && previous !== accountId()) {
      setPage("account");
      setIntent(null);
      setSaveFailed(false);
      setTrial(null);
      clearTrial();
    }
    if (signedIn && page() === "welcome") open("account");
  }
  function save(id) {
    setIntent(null);
    if (!id || id !== accountId() || !trial()?.done) return false;
    setSaveFailed(false);
    if (!storeTrial(trial(), id)) { setSaveFailed(true); return false; }
    setSaved(trial());
    clearTrial();
    setTrial(null);
    return true;
  }
  return { page, trial, saved, saving: intent, accountId, saveFailed, memoryOnly, update, open, start, accountChanged, save,
    beginHandoff() {
      const request = intent();
      if (!request) return null;
      return id => {
        if (request !== intent() || request.trial !== trial() || page() !== "account") return false;
        return save(id);
      };
    },
  };
}

export function FirstIronTrial({ flow, t }) {
  const state = flow.trial;
  const stock = () => inventory(state());
  const initialGoal = t("炼一炉铁，尽量多留些矿石。", "Smelt iron and keep as much spare ore as possible.");
  const [goal, setGoal] = createSignal(initialGoal);
  const byokAvailable = supportsTrialByok();
  const [byok, setByok] = createSignal(false);
  const [ready, setReady] = createSignal(null);
  const [hasKey, setHasKey] = createSignal(false);
  const [running, setRunning] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const [plan, setPlan] = createSignal([]);
  const [history, setHistory] = createSignal([]);
  let pending, keyField;
  function clearInput() {
    if (keyField) keyField.value = "";
    setHasKey(false);
  }
  const focusButton = button => queueMicrotask(() => {
    if (button.isConnected && document.activeElement === document.body) button.focus();
  });
  function cancel(message = "") {
    clearInput();
    if (pending) {
      pending.key = "";
      pending.controller.abort();
    }
    pending = null;
    setRunning(false);
    setPlan([]);
    setNotice(message);
  }
  const stop = () => cancel(byok()
    ? t("已停止。已发出的请求仍可能计费。", "Stopped. Sent requests may still be billed.")
    : t("已停止。", "Stopped."));
  function pause() {
    if (pending) stop();
    else clearInput();
  }
  function visibility() {
    if (document.hidden) pause();
    else void deviceReady().then(setReady);
  }
  onMount(() => {
    void deviceReady().then(setReady);
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", pause);
  });
  onCleanup(() => {
    document.removeEventListener("visibilitychange", visibility);
    window.removeEventListener("pagehide", pause);
    cancel();
  });

  function act(action, source) {
    clearInput();
    const before = state();
    const next = advanceTrial(before, action);
    if (before === next) return;
    const end = inventory(next);
    setHistory(rows => [...rows, { source, action, ...end }]);
    flow.update(next);
  }
  function guide() {
    if (pending || !state().tips || state().done) return;
    clearInput();
    flow.update({ ...state(), tips: state().tips - 1 });
    setNotice(t("规则提示 · ", "Rule hint · ") + labels()[choices(state())[0]]);
  }
  async function run() {
    if (pending || state().done || !goal().trim()) return;
    if (document.hidden || (byok() ? !byokAvailable || !keyField?.value.trim() : !ready())) return;
    const job = { controller: new AbortController(), key: byok() ? keyField.value.trim() : "" };
    const credential = byok() ? () => pending === job && !document.hidden ? job.key : "" : undefined;
    clearInput();
    const objective = goal().trim();
    const source = credential ? "DeepSeek · BYOK" : t("设备 AI", "Device AI");
    pending = job;
    setRunning(true);
    setNotice("");
    try {
      for (let step = 0; step < 4 && !state().done; step++) {
        const before = state();
        const signal = AbortSignal.any([job.controller.signal, AbortSignal.timeout(15000)]);
        const proposed = await Promise.race([
          nextTrialPlan(before, objective, signal, credential),
          new Promise((_, reject) => signal.addEventListener("abort", () => reject(Error("timeout")), { once: true })),
        ]);
        if (pending !== job || state() !== before) return;
        if (proposed[0] === "stop") {
          setNotice(source + t(" 决定停下。可以调整目标或手动继续。", " chose to stop. Revise your goal or continue manually."));
          return;
        }
        setPlan(proposed);
        await new Promise(resolve => setTimeout(resolve, 700));
        if (pending !== job || state() !== before) return;
        act(proposed[0], source);
        setPlan([]);
      }
    } catch (error) {
      if (pending !== job) return;
      const reason = error.message === "invalid_plan" ? t("计划不符合当前资源条件。", "Invalid plan for current resources. ")
        : !credential ? t("设备 AI 暂不可用。", "Device AI unavailable. ")
        : error.code === "authentication_failed" ? t("DeepSeek 未接受这个 Key。", "DeepSeek rejected this key. ")
        : t("DeepSeek 请求未完成，请检查网络或账户。", "DeepSeek unavailable. Check your network or account. ");
      setNotice(reason + t("进度已保留，可手动继续。", "Progress kept. Continue manually."));
    } finally {
      job.key = "";
      if (pending === job) { pending = null; setRunning(false); setPlan([]); }
    }
  }
  const labels = () => ({
    near: t("去近矿 · 用 2 电采 4 矿", "Mine nearby · 2 power for 4 ore"),
    far: t("去远矿 · 用 6 电采 8 矿", "Mine farther · 6 power for 8 ore"),
    build: t("用 1 套炉件建炉", "Build with 1 furnace kit"),
    charge: t("展开太阳能板 · 补 2 电", "Deploy solar panel · gain 2 power"),
    stop: t("停止", "Stop"),
    smelt: t("冶炼 · 用 4 矿和 8 电", "Smelt · use 4 ore and 8 power"),
  });
  const report = () => {
    if (state().done) return t("出炉了！3 铁锭、1 炉渣。近矿能留 2 电，远矿能留 4 矿。", "3 ingots and 1 slag! The near route saves 2 power, the far route saves 4 ore.");
    if (state().built && !state().route) return t("炉已建成。选一处矿区，至少采 4 矿。", "Furnace built. Mine at least 4 ore.");
    if (state().charged && !state().built) return t("补能完成。现在可以建炉。", "Recharged. Ready to build.");
    if (!state().route) return t("我是临时机器人 R7。冶炼需要 4 矿和 8 电。我们是省电，还是多带些矿？", "I'm R7, your trial robot. We need 4 ore and 8 power. Save power or bring back extra ore?");
    if (!state().built) return state().route === "near"
      ? t("近矿取回 4 矿，花了 2 电。用随船炉件建一座冶炼炉吧。", "Mined 4 ore for 2 power. Let's build a furnace.")
      : t("远矿取回 8 矿，花了 6 电。先用炉件建炉。", "Mined 8 ore for 6 power. Let's build a furnace.");
    return stock().power < 8
      ? t("冶炼炉建好了，但还差 2 电。先补能就能开炉。", "Furnace ready. We're 2 power short. Recharge first.")
      : t("炉子和电力都准备好了。开炉后看看还能剩下什么。", "Furnace powered up. Check what's left after smelting.");
  };
  return <section class="trial-mission">
    <small>{t("独立教学 · 产物不带入正式世界", "Tutorial · goods stay here")}</small>
    <div class="trial-stock">
      <span>{t("电力", "Power")} <b>{stock().power}</b></span>
      <span>{t("铁矿", "Ore")} <b>{stock().ore}</b></span>
      <span>{state().built ? t("炉已建成", "Furnace built") : t("炉件 × 1", "1 kit")}</span>
    </div>
    <p role="status">{report()}</p>
    <Show when={history().length}>
      <ol class="trial-log" aria-label={t("执行记录", "Action log")}>
        <For each={history()}>{row => <li>{row.source} · {labels()[row.action]} → {row.power} {t("电", "power")} / {row.ore} {t("矿", "ore")}</li>}</For>
      </ol>
    </Show>
    <Show when={!state().done} fallback={<>
      <p>{t("只在当前浏览器按账号保存教学记录。正式世界另行检查资格。", "Save this tutorial on this browser for your account. World access is checked separately.")}</p>
      <button type="button" class="trial-action" onClick={() => {
        flow.open("account", true);
        if (flow.accountId()) flow.save(flow.accountId());
      }}>
        {flow.accountId() ? t("保存记录并返回账号", "Save and return to account") : t("保存并进入世界", "Save and enter world")}
      </button>
      <button type="button" onClick={() => { cancel(); setByok(false); setHistory([]); setGoal(initialGoal); flow.start(true); }}>{t("再玩一次", "Play again")}</button>
    </>}>
      <Show when={ready() || byok() || running()}>
        <label class="trial-field">{t("给 R7 的目标", "Goal for R7")}
          <textarea rows="2" maxLength={160} disabled={running()} value={goal()}
            onInput={e => { setGoal(e.currentTarget.value); setNotice(""); }} />
        </label>
      </Show>
      <Show when={!running()} fallback={<>
        <div aria-live="polite">{plan().length
          ? t("计划 · ", "Plan · ") + plan().map(a => labels()[a]).join(" → ")
          : t("R7 正在根据现状决策…", "R7 is deciding from current resources…")}</div>
        <button type="button" ref={focusButton} onClick={stop}>{t("停止执行", "Stop run")}</button>
      </>}>
        <Show when={byokAvailable}>
          <select aria-label={t("决策方式", "Decision mode")} value={byok() ? "byok" : "device"}
            onChange={e => { clearInput(); setByok(e.currentTarget.value === "byok"); setNotice(""); }}>
            <option value="device">{t("端侧 AI · 仅本机", "On-device AI · local only")}</option>
            <option value="byok">{t("自带 DeepSeek Key · 自费", "My DeepSeek key · paid")}</option>
          </select>
        </Show>
        <Show when={byok()} fallback={<>
          <small>{ready() === null ? t("正在检查本机 AI…", "Checking on-device AI…")
            : ready() ? t("目标留在本机，每次最多 4 步。", "Your goal stays on this device. Up to 4 steps.")
            : byokAvailable ? t("本机 AI 未就绪。可直接手动玩，或选择自带 DeepSeek Key。", "No local AI ready. Play manually or choose your own DeepSeek key.")
            : t("本机 AI 未就绪，请直接选择下方动作。", "No local AI ready. Choose a manual action below.")}</small>
          <Show when={ready()}>
            <button type="button" class="trial-action" ref={focusButton} disabled={!goal().trim()} onClick={run}>{t("让 R7 执行", "Run with R7")}</button>
          </Show>
        </>}>
          <label class="trial-field">{t("本次使用的 DeepSeek API Key", "DeepSeek API key for this run")}
            <input type="password" autocomplete="off" spellcheck={false} maxLength={512} ref={keyField}
              onInput={e => { setHasKey(!!e.currentTarget.value.trim()); setNotice(""); }} />
          </label>
          <small>{t("浏览器直连 DeepSeek Flash，发送目标和教学状态。Key 仅本次使用，不保存。费用由你的账户承担，停止前发出的请求仍可能计费。", "Your browser sends your goal and tutorial state directly to DeepSeek Flash. Your key is used only for this run and never saved. Your account pays, including requests sent before stopping.")}</small>
          <button type="button" class="trial-action" disabled={!hasKey() || !goal().trim()} onClick={run}>
            {t("用我的 Key 付费执行（最多 4 次请求）", "Run at my expense (up to 4 requests)")}
          </button>
        </Show>
        <Show when={notice()}><div role="status">{notice()}</div></Show>
        <div class="trial-manual">
          <For each={choices(state())}>{action =>
            <button type="button" onClick={() => { setNotice(""); act(action, t("手动", "Manual")); }}>{labels()[action]}</button>}
          </For>
          <button type="button" disabled={!state().tips} onClick={guide}>{t("规则提示 · 剩余 ", "Rule hints · left ") + state().tips}</button>
        </div>
      </Show>
    </Show>
    <Show when={flow.memoryOnly()}><small>{t("本页关闭后进度会丢失。", "Progress lasts only while this page stays open.")}</small></Show>
    <button type="button" onClick={() => flow.open(flow.accountId() ? "account" : "welcome")}>{t("返回", "Back")}</button>
  </section>;
}
