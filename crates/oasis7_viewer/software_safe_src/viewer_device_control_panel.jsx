import { createSignal, For, onCleanup, onMount, Show, createUniqueId } from "solid-js";

const KNOWN_DEVICE_MATERIAL_LABELS = Object.freeze({
  iron_ore: ["铁矿石", "Iron ore"],
  iron_ingot: ["精炼铁锭", "Iron ingot"],
  refined_iron: ["精炼铁锭", "Refined iron"],
  copper_ore: ["铜矿石", "Copper ore"],
  copper_wire: ["铜导线", "Copper wire"],
  alloy_plate: ["合金板", "Alloy plate"],
  carbon_fuel: ["碳燃料", "Carbon fuel"],
  polymer_resin: ["聚合物树脂", "Polymer resin"],
  water_ice: ["水冰", "Water ice"],
  rare_earth_oxide: ["稀土氧化物", "Rare-earth oxide"],
  sulfide_ore: ["硫化物矿", "Sulfide ore"],
  silicate_matrix: ["硅酸盐基质", "Silicate matrix"],
  hydrated_mineral: ["含水矿物", "Hydrated mineral"],
  repair_kit: ["维修组件", "Repair kit"],
  hardware_part: ["五金构件", "Hardware part"],
  maintenance_part: ["维护备件", "Maintenance part"],
  structural_frame: ["结构框架", "Structural frame"],
  smelter_slag: ["冶炼炉渣", "Smelter slag"],
  electricity: ["电力", "Electricity"],
});

const KNOWN_MARKET_FIELD_LABELS = Object.freeze({
  unit_price: ["单价", "unit price"],
  price: ["价格", "price"],
  cost: ["成本", "cost"],
  oc_amount: ["OC 金额", "OC amount"],
  side: ["方向", "side"],
  amount: ["数量", "amount"],
  fee: ["手续费", "fee"],
  status: ["状态", "status"],
  lot_size: ["批量", "lot size"],
  settlement_tick: ["结算时刻", "settlement tick"],
  quote_id: ["报价编号", "quote ID"],
  venue: ["市场", "venue"],
  currency: ["币种", "currency"],
});

const KNOWN_MARKET_VALUE_LABELS = Object.freeze({
  buy: ["采购", "Buy"],
  sell: ["售出", "Sell"],
  settled: ["已结算", "settled"],
  unconfirmed: ["待确认", "unconfirmed"],
  pending: ["待确认", "pending"],
  open: ["开放", "open"],
  closed: ["已关闭", "closed"],
  active: ["生效中", "active"],
  expired: ["已过期", "expired"],
});

const formatMaterialKind = (kind, t) => {
  const key = String(kind ?? "").trim();
  const known = KNOWN_DEVICE_MATERIAL_LABELS[key];
  return known ? t(known[0], known[1]) : key;
};

const formatMarketValue = (value, t) => {
  const key = String(value ?? "").trim();
  const knownVal = KNOWN_MARKET_VALUE_LABELS[key] || KNOWN_DEVICE_MATERIAL_LABELS[key];
  return knownVal ? t(knownVal[0], knownVal[1]) : String(value);
};

const format = (rows, t) => rows?.map(row => formatMaterialKind(row.kind, t) + " × " + String(row.amount)).join(", ") || "—";

export const formatMarketQuote = (rows, t) => (rows || []).map((entry) => {
  if (!entry || typeof entry !== "object") return String(entry ?? "");
  const kindLabel = entry.kind ? formatMaterialKind(entry.kind, t) : t("市场报价", "Market");
  if (
    entry.requested_amount !== undefined
    || entry.local_available_amount !== undefined
    || entry.local_deficit_amount !== undefined
    || entry.effective_cost_index_ppm !== undefined
  ) {
    const parts = [kindLabel];
    if (entry.requested_amount != null) parts.push(`${t("需求", "Req")} ${entry.requested_amount}`);
    if (entry.local_available_amount != null) parts.push(`${t("本仓", "Local")} ${entry.local_available_amount}`);
    if (entry.world_available_amount != null) parts.push(`${t("全网", "World")} ${entry.world_available_amount}`);
    if (Number(entry.local_deficit_amount) > 0) parts.push(`${t("缺口", "Deficit")} ${entry.local_deficit_amount}`);
    if (Number(entry.transit_loss_bps) > 0) parts.push(`${t("损耗", "Transit")} ${(Number(entry.transit_loss_bps) / 100).toFixed(2)}%`);
    if (Number(entry.governance_tax_bps) > 0) parts.push(`${t("税率", "Tax")} ${(Number(entry.governance_tax_bps) / 100).toFixed(2)}%`);
    if (entry.effective_cost_index_ppm != null) parts.push(`${t("成本系数", "Cost idx")} ${(Number(entry.effective_cost_index_ppm) / 1_000_000).toFixed(2)}x`);
    return parts.join(" · ");
  }
  const amount = entry.amount != null ? ` × ${entry.amount}` : "";
  const price = entry.unit_price ?? entry.price ?? entry.cost ?? entry.oc_amount;
  const side = entry.side === "buy" ? t("采购", "Buy") : entry.side === "sell" ? t("售出", "Sell") : "";
  const head = [side, `${kindLabel}${amount}`.trim()].filter(Boolean).join(" ");
  if (price != null) return `${head} @ ${price}`;
  const omittedKeys = new Set(["kind", ...(entry.amount != null ? ["amount"] : []), ...(side ? ["side"] : [])]);
  const extra = Object.entries(entry)
    .filter(([k, v]) => !omittedKeys.has(k) && v !== null && v !== undefined && typeof v !== "object")
    .map(([k, v]) => {
      const knownField = KNOWN_MARKET_FIELD_LABELS[k];
      const fieldLabel = knownField ? t(knownField[0], knownField[1]) : k.replace(/_/g, " ");
      return `${fieldLabel}: ${formatMarketValue(v, t)}`;
    })
    .join(" · ");
  return [head, extra].filter(Boolean).join(" · ");
}).filter(Boolean).join("; ");

const formatHandoverPreview = (raw, t) => {
  try {
    const parsed = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && parsed.handover_id && parsed.device_fingerprint) {
      const fp = String(parsed.device_fingerprint);
      const shortFp = fp.length > 16 ? `${fp.slice(0, 8)}…${fp.slice(-6)}` : fp;
      return `${t("交接单号", "Handover")}: ${parsed.handover_id} · ${t("设备指纹", "Device")}: ${shortFp}`;
    }
  } catch { /* fallback */ }
  return raw;
};

export function DeviceControlPanel(props) {
  const t = props.t;
  const controller = new AbortController();
  const [state, setState] = createSignal();
  const [busy, setBusy] = createSignal(false);
  const [viewing, setViewing] = createSignal(false);
  const [copied, setCopied] = createSignal(false);
  const [codeInvalid, setCodeInvalid] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const [noticeTone, setNoticeTone] = createSignal("status");
  const setStatusNotice = (msg) => { setNoticeTone("status"); setNotice(msg); };
  const setAlertNotice = (msg) => { setNoticeTone("alert"); setNotice(msg); };
  const noticeId = `device-control-notice-${createUniqueId()}`;
  let panelRef, mapToggle, previewCancelRef, previewTriggerKey = null;
  const showMap = () => {
    if (viewing()) {
      api.hideMap();
      setViewing(false);
      return;
    }
    void act(async () => {
      await api.showMap(() => {
        if (!active()) return;
        setViewing(false);
        setAlertNotice(t("地图已断开，请重新核对。", "Map disconnected. Refresh to check access."));
      });
      if (active()) {
        setViewing(true);
        queueMicrotask(() => mapToggle?.focus());
      }
    });
  };
  const [preview, setPreview] = createSignal();
  const [scope, setScope] = createSignal();
  const [target, setTarget] = createSignal("");
  const [grant, setGrant] = createSignal("");
  const [factory, setFactory] = createSignal("");
  const [code, setCode] = createSignal("");
  const [batches, setBatches] = createSignal("1");
  const [until, setUntil] = createSignal("");
  const [resume, setResume] = createSignal();
  const [receipt, setReceipt] = createSignal();
  let api;
  const active = () => !controller.signal.aborted;
  const run = command => api.run(command);
  const refresh = async () => {
    const value = await run({ kind: "status" });
    if (!active()) return;
    setState(value);
    if (!until()) setUntil(value.control.proof_until_tick);
    if (!grant()) setGrant(value.control.offer?.grant_id || value.control.current?.grant_id || "");
  };

  async function act(work) {
    if (busy() || !active()) return;
    setBusy(true);
    setStatusNotice("");
    setReceipt();
    try {
      if (!api) {
        const opened = await props.open({ devicePanel: true, accountId: props.accountId, signal: controller.signal });
        if (!active()) { opened?.close?.(); return; }
        if (!opened?.run) throw Error();
        api = opened;
      }
      await work();
    } catch (error) {
      if (!active()) return;
      previewTriggerKey = null;
      setPreview();
      setResume();
      try { if (api && active()) await refresh(); } catch { if (active()) setState(); }
      if (!active()) return;
      const status = error?.diagnostic?.httpStatus ?? error?.status;
      const serverCode = error?.diagnostic?.serverCode ?? error?.code;
      if (error?.code === "participant_account_changed" || status === 401 || ["session_expired", "authentication_failed"].includes(serverCode)) {
        setAlertNotice(t("登录会话已过期或已切换账号。请返回重新核对登录状态后再试。", "Sign-in session expired or account changed. Go back to verify your sign-in and try again."));
      } else if (status === 403 || ["csrf_failed", "origin_rejected", "reauth_required"].includes(serverCode)) {
        setAlertNotice(t("请求被权限或安全校验拒绝（HTTP 403）。请刷新核对当前设备授权后再试。", "Request rejected by permission or security check (HTTP 403). Refresh and verify device authorization before retrying."));
      } else {
        setAlertNotice(t("未确认。请核对登录、设备授权和世界状态。结果未知时先查原单。", "Unconfirmed. Check login, device access and world state. Check the original request before retrying."));
      }
    } finally {
      if (active()) setBusy(false);
    }
  }

  const focusPreviewCancel = () => {
    queueMicrotask(() => {
      if (active() && !busy() && preview() && previewCancelRef?.isConnected) {
        previewCancelRef.focus();
      }
    });
  };

  function cancelPreview() {
    const key = previewTriggerKey;
    previewTriggerKey = null;
    setPreview();
    queueMicrotask(() => {
      if (!active() || !panelRef?.isConnected) return;
      if (key === "revoke") {
        const details = panelRef.querySelector("details[data-revoke-details]");
        if (details) details.open = true;
      }
      const btn = key ? panelRef.querySelector(`[data-preview-trigger="${key}"]:not(:disabled)`) : null;
      (btn || panelRef.querySelector("fieldset button:not(:disabled)") || mapToggle)?.focus?.();
    });
  }

  function prepare(choice) {
    if (busy() || !active()) return;
    const activeTrigger = typeof document !== "undefined" ? document.activeElement?.dataset?.previewTrigger : null;
    const triggerKey = activeTrigger || choice?.kind || null;
    void act(async () => {
      const nextPreview = await run({ kind: "preview", choice });
      if (!active()) return;
      previewTriggerKey = triggerKey;
      setPreview(nextPreview);
    }).then(focusPreviewCancel);
  }
  function authorize(single) {
    if (busy() || !active()) return;
    let device = {};
    if (single) {
      try {
        const parsed = JSON.parse(code());
        if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)
          || typeof parsed.handover_id !== "string" || !parsed.handover_id.trim()
          || typeof parsed.device_fingerprint !== "string" || !parsed.device_fingerprint.trim()) {
          throw new Error("invalid_handover_code");
        }
        device = parsed;
      } catch {
        setCodeInvalid(true);
        setAlertNotice(t("交接码格式无效。请粘贴新设备生成的完整交接码 JSON。", "Invalid handover code format. Paste the complete JSON code generated on the new device."));
        return;
      }
    }
    const activeTrigger = typeof document !== "undefined" ? document.activeElement?.dataset?.previewTrigger : null;
    const triggerKey = activeTrigger || (single ? "single" : "preauthorize");
    void act(async () => {
      const choice = { kind: single ? "single" : "preauthorize", task_id: scope().task_id, max_batches: batches(),
        valid_until_tick: until(), ...(single ? { handover_id: device.handover_id, device_fingerprint: device.device_fingerprint } : {}) };
      const nextPreview = await run({ kind: "preview", choice });
      if (!active()) return;
      previewTriggerKey = triggerKey;
      setPreview(nextPreview);
    }).then(focusPreviewCancel);
  }
  function confirm() {
    void act(async () => {
      const view = preview();
      previewTriggerKey = null;
      setPreview();
      const answer = await run({ kind: "confirm", view });
      setStatusNotice(t("请求已送出，等待世界确认。", "Sent. Waiting for world confirmation."));
      setState({ ...state(), operation: answer.operation, pending: true });
      await refresh();
    });
  }
  function lookup() {
    void act(async () => {
      const result = await run({ kind: "lookup", operation: state().operation });
      setReceipt(result);
      if (result.status === "expired") setAlertNotice(t("已过期，未在当前世界记录中找到原单。", "Expired. No matching request in the current world."));
      if (result.status === "unconfirmed") setStatusNotice(t("世界尚未确认，请稍后查原单。", "Still unconfirmed. Check again later."));
      await refresh();
    });
  }
  function inspect() {
    void act(async () => {
      const view = await run({ kind: "scope" });
      setFactory(view.factories[0] || "");
      setScope(view);
    });
  }

  onMount(() => void act(refresh));
  onCleanup(() => { controller.abort(); api?.close(); });
  const action = () => preview()?.request?.change;
  const limit = () => preview()?.offer || action()?.grant;
  const confirmText = () => ({
    accept: t("确认在此设备接手", "Confirm transfer to this device"),
    preauthorize: t("允许近期登录的设备接手", "Allow a freshly authenticated device"),
    single: t("只批准指定设备", "Approve the specified device only"),
    revoke: t("确认撤销", "Confirm revocation"),
    produce: t("确认生产一批", "Confirm one batch"),
  })[preview()?.kind];
  const formatBatchesLeft = count => Number(count) === 1
    ? t("1 批可用", "1 batch left")
    : `${count} ${t("批可用", "batches left")}`;
  const formatBatchLimit = count => Number(count) === 1
    ? t("1 批", "1 batch")
    : `${count} ${t("批", "batches")}`;
  const formatTickDuration = count => Number(count) === 1
    ? t("1 个时刻", "1 tick")
    : `${count} ${t("个时刻", "ticks")}`;
  return <div ref={panelRef} class="device-control" data-device-map={viewing() ? "visible" : "hidden"}>
    <h1 id="local-entry-title">{t("设备交接与生产", "Transfer and production")}</h1>
    <Show when={state()?.installed}>
      <button ref={mapToggle} type="button" aria-pressed={viewing() ? "true" : "false"} aria-busy={busy() ? "true" : undefined} onClick={showMap} disabled={busy()}>
        {viewing() ? t("返回生产面板", "Back to production") : t("在地图上查看机器人", "Show robot on map")}
      </button>
    </Show>
    <p id={noticeId} role={busy() ? "status" : noticeTone()}>{busy() ? t("正在核对…", "Checking…") : notice()}</p>
    <Show when={receipt()?.status === "committed"}>
      <p>{t("已提交至世界", "Committed")} · {t("代次", "Generation")} {receipt().generation} · {t("时刻", "Tick")} {receipt().committed_tick}</p>
      <Show when={receipt().delivery}>{delivery =>
        <p>{delivery().status === "settled" ? t("已结算", "Settled") + " · " + format(delivery().produce, t)
          : t("已开工，结算待核对。", "Started. Settlement pending.")}</p>}
      </Show>
    </Show>
    <fieldset hidden={viewing()} disabled={busy() || viewing()} aria-busy={busy() ? "true" : undefined}>
      <Show when={state()}>{data => <>
        <small>{data().world} · {data().agent} · {t("时刻", "Tick")} {data().control.logical_tick} · {t("代次", "Generation")} {data().control.generation}</small>
        <Show when={data().operation}>
          <small>{data().operation}</small>
          <button onClick={lookup}>{t("查原单与结算", "Check original and settlement")}</button>
        </Show>
        <Show when={!data().pending}>
          <Show when={preview()} fallback={<>
            <Show when={!data().current}>
              <small>{t("请先绑定账号。新设备请在正式登录后 5 分钟内确认接手。", "Link your account first. Confirm on the new device within five minutes of signing in.")}</small>
              <button onClick={() => act(async () => { setCopied(false); setTarget(JSON.stringify(await run({ kind: "target" }))); })}>
                {t("生成本机交接码", "Prepare this device")}
              </button>
              <Show when={target()}>
                <label>{t("仅发给原设备核对", "Share only with the original device")}
                  <textarea readOnly value={target()} onFocus={e => e.currentTarget.select()} />
                </label>
                <button
                  type="button"
                  data-testid="device-copy-handover-code"
                  onClick={() => {
                    const writeText = globalThis.navigator?.clipboard?.writeText;
                    if (typeof writeText !== "function") {
                      setCopied(false);
                      setAlertNotice(t("当前环境不支持自动复制，请手动全选复制上方交接码。", "Automatic copy is unavailable; select and copy the handover code manually."));
                      return;
                    }
                    void Promise.resolve(writeText.call(globalThis.navigator.clipboard, target()))
                      .then(() => { if (active()) { setCopied(true); setStatusNotice(t("已复制交接码。", "Handover code copied.")); } })
                      .catch(() => {
                        if (!active()) return;
                        setCopied(false);
                        setAlertNotice(t("复制未完成，请手动全选复制上方交接码。", "Copy failed; select and copy the handover code manually."));
                      });
                  }}
                >
                  {copied() ? t("已复制交接码", "Code copied") : t("复制交接码", "Copy code")}
                </button>
                <Show when={data().control.offer} fallback={<small>{t("角色已保留，等待原设备授权。", "Player saved. Awaiting approval on the original device.")}</small>}>
                  <button type="button" data-preview-trigger="accept" onClick={() => prepare({ kind: "accept" })}>{t("核对接手范围", "Review transfer")}</button>
                </Show>
              </Show>
            </Show>
            <Show when={data().current && !data().installed}>
              <Show when={resume()} fallback={<button onClick={() => act(async () => setResume(await run({ kind: "resume" })))}>
                {t("核对当前会话", "Check current session")}
              </button>}>
                <button onClick={() => act(async () => {
                  await run({ kind: "join", confirmed: resume() }); setResume(); await refresh();
                })}>{t("在此继续，替换旧会话", "Continue here and replace prior session")} · {resume().expectedEpoch}</button>
              </Show>
            </Show>
            <button onClick={inspect}>{t("查看原任务和工厂", "Inspect original task and factories")}</button>
            <Show when={scope()}>{view => <>
              <p>{view().task_id} · {view().factories.join(", ") || t("未找到工厂", "No factory")}</p>
              <Show when={data().installed && view().factories.length}>
                <label>{t("工厂", "Factory")}
                  <select value={factory()} onChange={e => setFactory(e.currentTarget.value)}>
                    <For each={view().factories}>{value => <option value={value}>{value}</option>}</For>
                  </select>
                </label>
                <small>{data().control.current?.task_id} · {formatBatchesLeft(data().control.current?.remaining_batches)}</small>
                <button type="button" data-preview-trigger="produce" onClick={() => prepare({ kind: "produce", factory_id: factory(), recipe_id: "recipe.smelter.iron_ingot" })}>
                  {t("核价 · 一批铁锭", "Quote one batch of iron ingots")}
                </button>
              </Show>
              <Show when={!data().current}>
                <label>{t("授权批数", "Batch allowance")}<input inputmode="numeric" value={batches()} onInput={e => setBatches(e.currentTarget.value)} /></label>
                <label>{t("到期时刻", "Expires at tick")}<input inputmode="numeric" value={until()} onInput={e => setUntil(e.currentTarget.value)} /></label>
                <label>{t("目标设备交接码", "Target device code")}<textarea value={code()} aria-invalid={codeInvalid() ? "true" : undefined} aria-describedby={codeInvalid() ? noticeId : undefined} onInput={e => { setCode(e.currentTarget.value); if (codeInvalid()) { setCodeInvalid(false); setStatusNotice(""); } }} /></label>
                <button type="button" data-preview-trigger="single" onClick={() => authorize(true)}>{t("核对单次批准", "Review one-time approval")}</button>
                <button type="button" data-preview-trigger="preauthorize" onClick={() => authorize(false)}>{t("核对预授权", "Review preauthorization")}</button>
              </Show>
            </>}</Show>
            <details data-revoke-details><summary>{t("原设备撤销授权", "Revoke on original device")}</summary>
              <label>{t("授权编号", "Grant ID")}<input value={grant()} onInput={e => setGrant(e.currentTarget.value)} /></label>
              <button type="button" data-preview-trigger="revoke" onClick={() => prepare({ kind: "revoke", grant_id: grant() })}>{t("核对撤销", "Review revocation")}</button>
            </details>
          </>}>
            <h2>{confirmText()}</h2>
            <small>{preview().world} · {preview().genesis}</small>
            <Show when={limit()}>{terms =>
              <p>{terms().task_id} · {formatBatchLimit(terms().remaining_batches ?? terms().max_batches)} · {t("截至时刻", "through Tick")} {terms().valid_until_tick ?? terms().valid_until}</p>}
            </Show>
            <Show when={action()?.grant?.approval?.single}>
              <small data-testid="device-handover-preview">{formatHandoverPreview(code(), t)}</small>
            </Show>
            <Show when={action()?.revoke}><small>{action().revoke.grant_id}</small></Show>
            <Show when={action()?.handover}>
              <small>{action().handover.grant_id} · {t("旧设备将失去生产权限。", "The old device loses production access.")}</small>
            </Show>
            <Show when={preview().summary}>{q => <>
              <p>{preview().request.factory_id} · {t("耗电", "Power")} {q().power} · {formatTickDuration(q().duration)}</p>
              <p>{format(q().consume, t)} → {format(q().produce, t)}</p>
              <Show when={q().byproducts?.length}><small>{t("副产物", "Byproducts")} · {format(q().byproducts, t)}</small></Show>
              <Show when={q().market?.length}><small data-testid="device-market-quote">{t("市场参考", "Market")} · {formatMarketQuote(q().market, t)}</small></Show>
            </>}</Show>
            <button type="button" onClick={confirm}>{confirmText()}</button>
            <button ref={previewCancelRef} type="button" onClick={cancelPreview}>{t("取消", "Cancel")}</button>
          </Show>
        </Show>
      </>}</Show>
      <button onClick={() => act(async () => { previewTriggerKey = null; setPreview(); setScope(); setResume(); await refresh(); })}>{t("重新核对", "Refresh")}</button>
    </fieldset>
    <button hidden={viewing()} onClick={props.back}>{t("返回", "Back")}</button>
  </div>;
}
