// @vitest-environment node
import { mkdir, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "vite";
import solid from "vite-plugin-solid";
import { expect, it } from "vitest";
import { browserExecutablePath, fullBrowserLaunchOptions, loadPlaywright } from "../../../scripts/playwright-module-loader.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const output = resolve(root, "../../output/playwright/browser-functional-regression/provider-cutover");
// The required Viewer job exports the verified pinned browser tools. Ordinary
// local unit runs without that toolchain explicitly skip this real-browser test.
const requiredViewer = process.env.GITHUB_ACTIONS === "true" && process.env.GITHUB_JOB === "viewer-js-required";
const hasBrowser = Boolean(process.env.AGENT_BROWSER_EXECUTABLE_PATH);
const labels = {
  en: { choice: "AI connection", options: ["Manual (no AI)", "On-device AI", "Bring your own key (BYOK)"], capability: "Check device capability", missing: /Model not installed; no automatic download/, device: "Check local model connection", byok: "Use your own model", credential: "Inference API key", empty: /No key saved\./, fees: /Your provider account pays/, save: "Save key" },
  "zh-CN": { choice: "AI 接入方式", options: ["手动（无需 AI）", "设备本地 AI", "自带模型 Key (BYOK)"], capability: "检查设备能力", missing: /模型未安装；不会自动下载/, device: "检查本地模型连接", byok: "自带模型连接", credential: "推理 API Key", empty: /尚未保存 Key。/, fees: /供应商账户付费/, save: "保存 Key" },
};

it.runIf(requiredViewer || hasBrowser)("captures the real provider panel in both languages at desktop and 360px, without model or world calls", async () => {
  if (!hasBrowser) throw new Error("Required Viewer CI did not activate the pinned browser tools");
  const { chromium } = loadPlaywright(import.meta.url);
  const executable = browserExecutablePath(process.env.AGENT_BROWSER_EXECUTABLE_PATH);
  const fixture = "test/browser_provider_visual_fixture.html";
  const result = await build({ configFile: false, root, mode: "production", plugins: [solid()],
    build: { write: false, rollupOptions: { input: resolve(root, fixture) } } });
  // Serve only the actual compiled fixture assets, in memory, on loopback.
  const files = new Map(result.output.map(file => ["/" + file.fileName, file.type === "chunk" ? file.code : file.source]));
  const server = createServer((req, res) => {
    const path = new URL(req.url, "http://localhost").pathname;
    const body = files.get(path);
    if (body === undefined) { res.writeHead(404); res.end(); return; }
    const contentType = path.endsWith(".html") ? "text/html" : path.endsWith(".css") ? "text/css" : "text/javascript";
    res.setHeader("Content-Type", `${contentType}; charset=utf-8`);
    res.end(body);
  });
  let browser;
  try {
    await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
    const base = `http://127.0.0.1:${server.address().port}`;
    browser = await chromium.launch({ ...fullBrowserLaunchOptions(executable), headless: true });
    await mkdir(output, { recursive: true });
    const evidence = [];
    for (const locale of Object.keys(labels)) for (const width of [1440, 360]) {
      const l = labels[locale], context = await browser.newContext({ viewport: { width, height: 1000 }, locale, deviceScaleFactor: 1, serviceWorkers: "block" });
      const blocked = [], errors = [];
      try {
        await context.route("**/*", async route => {
          const requested = new URL(route.request().url());
          if (requested.origin !== base || !["GET", "HEAD"].includes(route.request().method())) {
            blocked.push(requested.origin); return route.abort();
          }
          return route.continue();
        });
        const page = await context.newPage();
        page.on("pageerror", error => errors.push(error.message));
        await page.goto(`${base}/${fixture}?locale=${locale}`);
        const selector = page.getByRole("combobox", { name: l.choice, exact: true });
        await selector.waitFor({ timeout: 12000 });
        expect(await selector.inputValue()).toBe("manual");
        expect(await selector.locator("option").allTextContents()).toEqual(l.options);
        for (const source of ["manual", "device", "byok"]) {
          await selector.selectOption(source);
          expect(await selector.inputValue()).toBe(source);
          if (source === "manual") {
            expect(await page.getByLabel(l.credential, { exact: true }).count()).toBe(0);
            expect(await page.getByRole("button", { name: l.capability, exact: true }).count()).toBe(0);
            expect(await page.getByText(l.byok, { exact: true }).count()).toBe(0);
          } else if (source === "device") {
            await page.getByRole("button", { name: l.capability, exact: true }).click();
            await page.getByText(l.missing).waitFor();
            expect(await page.getByRole("button", { name: l.device, exact: true }).isDisabled()).toBe(true);
            expect(await page.getByLabel(l.credential, { exact: true }).count()).toBe(0);
          } else if (source === "byok") {
            await page.getByText(l.byok, { exact: true }).click();
            await page.getByText(l.empty).waitFor();
            await page.getByText(l.fees).waitFor();
            expect(await page.getByLabel(l.credential, { exact: true }).inputValue()).toBe("");
            expect(await page.getByRole("button", { name: l.save, exact: true }).isDisabled()).toBe(true);
          }
          const layout = await page.locator("#root").evaluate(node => ({ viewport: innerWidth, width: node.clientWidth, scroll: node.scrollWidth, docScroll: document.documentElement.scrollWidth,
            clippedPanels: [...node.querySelectorAll(".panel, .model-connection-panel")].filter(panel => panel.scrollWidth > panel.clientWidth + 1).length,
          }));
          expect(layout.viewport).toBe(width);
          expect(layout.scroll).toBeLessThanOrEqual(layout.width + 1);
          expect(layout.docScroll).toBeLessThanOrEqual(width + 1);
          expect(layout.clippedPanels).toBe(0);
          const file = `${locale}-${width}-${source}.png`;
          const image = await page.screenshot({ path: resolve(output, file), fullPage: true, animations: "disabled" });
          expect(image.byteLength).toBeGreaterThan(0);
          evidence.push({ locale, width, source, file, layout, bytes: image.byteLength });
        }
        expect(errors).toEqual([]); expect(blocked).toEqual([]);
      } finally { await context.close(); }
    }
    expect(evidence).toHaveLength(12);
    await writeFile(resolve(output, "provider-visual.json"), JSON.stringify({ fixtureOnly: true, browserVersion: browser.version(), evidence }, null, 2));
  } finally {
    try { await browser?.close(); } finally { if (server.listening) await new Promise(resolve => server.close(resolve)); }
  }
}, 90000);
