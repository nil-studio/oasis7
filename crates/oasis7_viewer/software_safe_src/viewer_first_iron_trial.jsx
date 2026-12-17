import { createSignal, For, onCleanup, Show } from "solid-js";
import { advanceTrial, choices, clearTrial, freshTrial, inventory, readTrial, storeTrial, trialHint } from "./viewer_first_iron_trial.js";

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
  const [hint, setHint] = createSignal(null);
  const [thinking, setThinking] = createSignal(false);
  let pending;
  function cancel() {
    pending?.abort();
    pending = null;
    setThinking(false);
    setHint(null);
  }
  onCleanup(cancel);
  async function guide() {
    if (pending || !state().tips || state().done) return;
    const request = new AbortController();
    pending = request;
    setThinking(true);
    flow.update({ ...state(), tips: state().tips - 1 });
    const timer = setTimeout(() => request.abort(), 4000);
    try {
      const answer = await trialHint(state(), request.signal);
      if (pending === request) setHint(answer);
    } finally {
      clearTimeout(timer);
      if (pending === request) { pending = null; setThinking(false); }
    }
  }
  function act(action) {
    cancel();
    flow.update(advanceTrial(state(), action));
  }
  const labels = () => ({
    near: t("去近矿 · 用 2 电采 4 矿", "Mine nearby · 2 power for 4 ore"),
    far: t("去远矿 · 用 6 电采 8 矿", "Mine farther · 6 power for 8 ore"),
    build: t("用 1 套炉件建炉", "Build with 1 furnace kit"),
    charge: t("展开太阳能板 · 补 2 电", "Deploy solar panel · gain 2 power"),
    smelt: t("冶炼 · 用 4 矿和 8 电", "Smelt · use 4 ore and 8 power"),
  });
  const report = () => {
    if (state().done) return t("出炉了！3 铁锭、1 炉渣。近矿能留 2 电，远矿能留 4 矿。", "3 ingots and 1 slag! The near route saves 2 power, the far route saves 4 ore.");
    if (!state().route) return t("我是临时机器人 R7。冶炼需要 4 矿和 8 电。我们是省电，还是多带些矿？", "I'm R7, your trial robot. We need 4 ore and 8 power. Save power or bring back extra ore?");
    if (!state().built) return state().route === "near"
      ? t("近矿取回 4 矿，花了 2 电。用随船炉件建一座冶炼炉吧。", "Mined 4 ore for 2 power. Let's build a furnace.")
      : t("远矿取回 8 矿，花了 6 电。先用炉件建炉。", "Mined 8 ore for 6 power. Let's build a furnace.");
    return stock().power < 8
      ? t("冶炼炉建好了，但还差 2 电。先补能就能开炉。", "Furnace ready. We're 2 power short. Recharge first.")
      : t("炉子和电力都准备好了。开炉后看看还能剩下什么。", "Furnace powered up. Check what's left after smelting.");
  };
  return <section class="trial-mission">
    <p>{t("本机教学 · 产物不带入正式世界", "Local tutorial · goods stay here")}</p>
    <div class="trial-stock">
      <span>{t("电力", "Power")} <b>{stock().power}</b></span>
      <span>{t("铁矿", "Ore")} <b>{stock().ore}</b></span>
      <span>{state().built ? t("炉已建成", "Furnace built") : t("炉件 × 1", "1 kit")}</span>
    </div>
    <p role="status">{report()}</p>
    <For each={choices(state())}>{action =>
      <button type="button" class="trial-action" onClick={() => act(action)}>{labels()[action]}</button>}
    </For>
    <Show when={!state().done} fallback={<>
      <p>{t("只在当前浏览器按账号保存教学记录。正式世界另行检查资格。", "Save this tutorial on this browser for your account. World access is checked separately.")}</p>
      <button type="button" class="trial-action" onClick={() => {
        flow.open("account", true);
        if (flow.accountId()) flow.save(flow.accountId());
      }}>
        {flow.accountId() ? t("保存记录并返回账号", "Save and return to account") : t("保存并进入世界", "Save and enter world")}
      </button>
      <button type="button" onClick={() => flow.start(true)}>{t("再玩一次", "Play again")}</button>
    </>}>
      <button type="button" disabled={thinking() || !state().tips} onClick={guide}>
        {thinking() ? t("思考中…", "Thinking…") : t("免费建议 · 剩余 ", "Free hints · left ") + state().tips}
      </button>
      <small aria-live="polite">{hint() ? (hint().model ? t("设备 AI 建议 · ", "Device AI · ") : t("规则提示 · ", "Rule hint · ")) + labels()[hint().action]
        : t("使用设备已有的 AI，无法使用时提供规则提示。", "Uses on-device AI when ready, otherwise rule hints.")}</small>
    </Show>
    <Show when={flow.memoryOnly()}><small>{t("本页关闭后进度会丢失。", "Progress lasts only while this page stays open.")}</small></Show>
    <button type="button" onClick={() => flow.open(flow.accountId() ? "account" : "welcome")}>{t("返回", "Back")}</button>
  </section>;
}
