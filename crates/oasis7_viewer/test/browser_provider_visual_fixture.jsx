// Development-only formal provider panel fixture. No real world, account, model,
// signing, inference, or billable call is used; the browser renders production UI.
import { render } from "solid-js/web";
import { BrowserByokSurface } from "../software_safe_src/browser_byok_surface.jsx";
import "../viewer_base.css";
import "../viewer_terminal_shell.css";

const locale = new URL(location.href).searchParams.get("locale") === "zh-CN" ? "zh-CN" : "en";
const forbidden = () => { throw new Error("Provider visual fixture forbids world and inference operations"); };
const modelSession = (modelSource) => ({
  subscribe: () => () => {},
  snapshot: () => modelSource === "device"
    ? { revision: 1, checked: false, source: "device", phase: "idle", callsReserved: 0, bytesReserved: 0 }
    : { revision: 1, checked: false, hasKey: false, callsReserved: 0, tokensReserved: 0 },
  availability: async () => "downloadable", probe: forbidden, save: forbidden,
});
const createSession = ({ modelSource }) => ({
  modelSource,
  modelSession: modelSource === "manual" ? null : modelSession(modelSource),
  // Render the credential/resource panels after a fixture-only task setup.
  snapshot: () => ({ phase: "ready", ready: true, formalNative: true }),
  subscribe: () => () => {}, prepare: forbidden, start: forbidden,
  stop() {}, dispose() {},
});

document.documentElement.lang = locale;
render(() => <main class="panel panel--stage" style="margin:auto;max-width:780px;min-width:0">
  <div class="panel__body stack">
    <h1>{locale === "en" ? "Formal provider UI fixture" : "正式模型界面夹具"}</h1>
    <BrowserByokSurface firstSession={true} config={{ servicePublicKey: "fixture", byokEnabled: true }}
      accountId="fixture-account" agentId="fixture-agent" ownerSigner={{ publicKey: "fixture-owner", sign: forbidden }} locale={locale}
      protocolLoader={async () => ({})} createOwnerEntry={() => ({ inspect: async () => ({ state: "formal_executor_setup", formalInspection: true, agentId: "fixture-agent", taskId: "fixture-task" }) })}
      createSession={createSession} />
  </div>
</main>, document.getElementById("root"));
