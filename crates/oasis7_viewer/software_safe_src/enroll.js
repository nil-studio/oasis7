import { localConfig, localOwner } from "./local_gateway_config.js";

async function enroll() {
  const fragment = location.hash;
  history.replaceState(null, "", location.pathname + location.search);
  if (!/^#[0-9a-f]{64}$/.test(fragment)) throw new Error("invalid launch");
  const config = await localConfig(true);
  const owner = await localOwner(config);
  const reply = await fetch("/local-owner", {
    method: "POST", body: fragment.slice(1) + ":" + owner.publicKeyHex, headers: { "content-type": "text/plain" },
    credentials: "omit", redirect: "error", mode: "same-origin", cache: "no-store", signal: AbortSignal.timeout(30000),
  });
  if (reply.status !== 200) throw new Error("enrollment refused");
}

const status = document.getElementById("status");
status.textContent = "正在绑定此浏览器并创建本地世界…";
enroll().then(() => {
  status.textContent = "绑定完成，正在进入世界…";
  setTimeout(() => location.replace("/"), 2000);
}).catch(() => {
  status.textContent = "绑定未确认。请使用同一浏览器配置，从启动器重新打开本地世界。";
});
