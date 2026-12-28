import { localConfig, localOwner, resolveLocalGatewayLocale } from "./local_gateway_config.js";

const locale = resolveLocalGatewayLocale();
const isZh = locale === "zh";
document.documentElement.lang = isZh ? "zh-CN" : "en";
if (!document.title || document.title === "Oasis7") {
  document.title = isZh ? "Oasis7 · 本地世界绑定" : "Oasis7 · Local World Enrollment";
}

export async function runLocalEnrollment({
  win = globalThis.window,
  doc = globalThis.document,
  fetchImpl = globalThis.fetch,
  loadConfig = localConfig,
  loadOwner = localOwner,
  zh = isZh,
} = {}) {
  const status = doc.getElementById("status");
  if (!status) return;
  status.textContent = zh
    ? "正在绑定此浏览器并创建本地世界…"
    : "Binding this browser and creating the local world…";
  let stage = "launch_fragment";
  let dispatched = false;
  try {
    const fragment = win.location.hash;
    win.history.replaceState(null, "", win.location.pathname + win.location.search);
    if (!/^#[0-9a-f]{64}$/.test(fragment)) {
      throw Object.assign(new Error("invalid launch"), { code: "invalid_launch_fragment" });
    }
    stage = "gateway_config";
    const config = await loadConfig(true);
    stage = "local_key";
    const owner = await loadOwner(config);
    stage = "enrollment_post";
    dispatched = true;
    const reply = await fetchImpl("/local-owner", {
      method: "POST",
      body: fragment.slice(1) + ":" + owner.publicKeyHex,
      headers: { "content-type": "text/plain" },
      credentials: "omit",
      redirect: "error",
      mode: "same-origin",
      cache: "no-store",
      signal: AbortSignal.timeout(30000),
    });
    if (reply.status !== 200) {
      dispatched = false;
      throw Object.assign(new Error("enrollment refused"), { code: "enrollment_refused", status: reply.status });
    }
    status.textContent = zh
      ? "绑定完成，正在进入世界…"
      : "Enrollment complete. Entering the world…";
    setTimeout(() => win.location.replace("/"), 2000);
  } catch (error) {
    const code = error?.code || stage;
    const message = code === "invalid_launch_fragment"
      ? (zh
        ? "启动链接已失效或缺少一次性绑定凭证。请从启动器重新打开本地世界。"
        : "Launch link expired or is missing its one-time enrollment token. Reopen the local world from the Launcher.")
      : code === "read_unavailable"
        ? (zh
          ? "无法连接本地世界网关（配置读取失败）。请确认启动器仍在运行后从启动器重新打开。"
          : "Cannot reach the local world gateway (configuration check failed). Confirm the Launcher is running and reopen.")
        : stage === "local_key"
          ? (zh
            ? "无法在此浏览器存储中创建本地签名密钥。请检查浏览器存储权限（不要使用禁用 IndexedDB 的无痕模式）后从启动器重新打开。"
            : "Cannot create a local signing key in browser storage. Check storage permissions (IndexedDB required) and reopen from the Launcher.")
          : code === "enrollment_refused"
            ? (zh
              ? "启动器拒绝了本次绑定请求（凭证可能已过期或世界已绑定）。请从启动器重新打开本地世界。"
              : "The Launcher refused this enrollment request (token may have expired or world is already bound). Reopen from the Launcher.")
            : (zh
              ? "绑定提交结果未确认（请求超时或连接中断）。若服务端已完成绑定，可直接打开本地世界核对；否则请使用同一浏览器配置从启动器重新打开。"
              : "Enrollment submission outcome is unconfirmed (timed out or interrupted). Open the local world to check if binding succeeded, or reopen from the Launcher in the same browser profile.");
    status.textContent = message;
    if (dispatched || code === "enrollment_refused") {
      const verifyLink = doc.createElement("a");
      verifyLink.href = "/";
      verifyLink.textContent = zh ? "打开本地世界核对状态" : "Open local world to verify";
      verifyLink.style.display = "inline-block";
      verifyLink.style.marginTop = "0.75rem";
      status.append(doc.createElement("br"), verifyLink);
    }
  }
}

if (globalThis.document?.getElementById("status")) {
  void runLocalEnrollment();
}
