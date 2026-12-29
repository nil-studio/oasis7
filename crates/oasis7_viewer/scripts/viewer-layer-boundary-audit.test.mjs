import assert from "node:assert/strict";
import { resolve } from "node:path";
import test from "node:test";
import {
  KNOWN_LAYER_DEBT,
  LAYER_BOUNDARY_RULES,
  auditViewerLayerBoundaries,
  evaluateLayerBoundaryLedger,
  isAuditedProductionSource,
  scanViewerLayerHitsInSource,
} from "./viewer-layer-boundary-audit.mjs";

const viewerRoot = resolve(new URL("..", import.meta.url).pathname);
const repoRoot = resolve(viewerRoot, "..", "..");

test("viewer software_safe_src and site/assets pass layer boundary audit with zero stale debt exemptions", async () => {
  const result = await auditViewerLayerBoundaries({ repoRoot, debtEntries: KNOWN_LAYER_DEBT });
  assert.deepEqual(result.failures, []);
  assert.equal(KNOWN_LAYER_DEBT.length, 0);
  assert.equal(result.debtFindings.length, 0);
});

test("excludes *.test.* and test_support/* or *_test_support.* files from production layer audit", () => {
  assert.equal(isAuditedProductionSource("crates/oasis7_viewer/software_safe_src/viewer_app.jsx"), true);
  assert.equal(isAuditedProductionSource("crates/oasis7_viewer/software_safe_src/viewer_app.test.jsx"), false);
  assert.equal(isAuditedProductionSource("crates/oasis7_viewer/software_safe_src/test_support/chaos_harness.js"), false);
  assert.equal(isAuditedProductionSource("crates/oasis7_viewer/software_safe_src/pixel_world_host_test_support.jsx"), false);
});

test("blocks blocking await reader.cancel() everywhere—including aliased readers, multiline chains, and optional calls—and rejects debt exemptions", () => {
  const l0RelPath = "crates/oasis7_viewer/software_safe_src/runtime_primitives/bounded_stream_primitive.js";
  const hits = scanViewerLayerHitsInSource(
    l0RelPath,
    [
      "export async function readBounded(response, entry) {",
      "  const r = response.body.getReader();",
      "  const readerRef = response.body?.getReader?.();",
      "  await entry.cancel(true, 'legitimate-business-rpc');",
      "  await r.cancel();",
      "  await (readerRef.cancel?.());",
      "  await response.body",
      "    .getReader()",
      "    .cancel();",
      "}",
    ].join("\n"),
  );
  assert.deepEqual(hits.get(LAYER_BOUNDARY_RULES.BLOCKING_READER_CANCEL), [5, 6, 7]);
  assert.equal(hits.has(LAYER_BOUNDARY_RULES.L0_RAW_STREAM_READER), false);

  const audited = new Map([[l0RelPath, hits]]);
  const withoutExemption = evaluateLayerBoundaryLedger(audited, []);
  assert.equal(withoutExemption.failures.length, 1);
  assert.match(withoutExemption.failures[0], /\[blocking-reader-cancel\]/);

  const withForbiddenExemption = evaluateLayerBoundaryLedger(audited, [
    {
      relPath: l0RelPath,
      rule: LAYER_BOUNDARY_RULES.BLOCKING_READER_CANCEL,
      maxHits: 3,
      owner: "viewer_engineer",
      trackingIssue: "#11486",
    },
  ]);
  assert.ok(withForbiddenExemption.failures.some((msg) => msg.includes("cannot be exempted in knownLayerDebt")));
});

test("allows L0 primitives in runtime_primitives/ and L1 sendJson in transport_session/, while blocking optional-call and post-comment-division bypasses", () => {
  const l0Source = [
    "export function openDb(indexedDB) {",
    "  const timer = setInterval?.(() => {}, 1000);",
    "  const reader = stream.getReader?.();",
    "  return { req: indexedDB.open?.('db', 1), timer, reader };",
    "}",
  ].join("\n");
  assert.equal(
    scanViewerLayerHitsInSource("crates/oasis7_viewer/software_safe_src/runtime_primitives/primitives.js", l0Source).size,
    0,
  );

  const unlayeredBlocked = scanViewerLayerHitsInSource(
    "crates/oasis7_viewer/software_safe_src/new_feature_module.js",
    `${l0Source}\nconst ratio = total /* comment */ / 2 + (sendJson?.({ type: "ping" }) ? 1 : 0) / 4;\n`,
  );
  assert.deepEqual(unlayeredBlocked.get(LAYER_BOUNDARY_RULES.L0_RAW_SET_INTERVAL), [2]);
  assert.deepEqual(unlayeredBlocked.get(LAYER_BOUNDARY_RULES.L0_RAW_STREAM_READER), [3]);
  assert.deepEqual(unlayeredBlocked.get(LAYER_BOUNDARY_RULES.L0_RAW_INDEXEDDB_OPEN), [4]);
  assert.deepEqual(unlayeredBlocked.get(LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON), [6]);

  const l1Allowed = scanViewerLayerHitsInSource(
    "crates/oasis7_viewer/software_safe_src/transport_session/guarded_ws_sender.js",
    'export function sendEpochJson(frame) { return sendJson(frame); }',
  );
  assert.equal(l1Allowed.has(LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON), false);
});

test("blocks L3 .jsx legacy_core imports/re-exports and raw storage even after self-closing JSX props or JSX text apostrophes, without false positives on JSX prose", () => {
  const jsxPath = "crates/oasis7_viewer/software_safe_src/new_surface.jsx";
  const jsxSource = [
    'import * as core from "./legacy_core.js";',
    'export { helper } from "./legacy_core.js";',
    "export function NewSurface() {",
    "  const lazy = () => import('./legacy_core.js');",
    "  return (",
    "    <div>",
    "      <Icon size={16} />",
    "      <p>Don't panic — saved in localStorage only.</p>",
    '      <button type="button" onClick={() => localStorage.clear()}>It\'s reset</button>',
    '      <span>{sessionStorage.getItem("tab")} {String(Boolean(core && lazy))}</span>',
    "    </div>",
    "  );",
    "}",
  ].join("\n");
  const hits = scanViewerLayerHitsInSource(jsxPath, jsxSource);
  assert.deepEqual(hits.get(LAYER_BOUNDARY_RULES.L3_JSX_LEGACY_CORE_IMPORT), [1, 2, 4]);
  assert.deepEqual(hits.get(LAYER_BOUNDARY_RULES.L3_JSX_RAW_WEB_STORAGE), [9, 10]);
});

test("enforces strict monotonic decrease on knownLayerDebt (ratchet down on partial migration and removal on zero)", () => {
  const targetPath = "crates/oasis7_viewer/software_safe_src/legacy_caller.js";
  const oneHitMap = new Map([
    [targetPath, scanViewerLayerHitsInSource(targetPath, 'sendJson({ type: "one" });')],
  ]);

  const stalePartial = evaluateLayerBoundaryLedger(oneHitMap, [
    { relPath: targetPath, rule: LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON, maxHits: 2, owner: "viewer_engineer", trackingIssue: "#11486" },
  ]);
  assert.equal(stalePartial.failures.length, 1);
  assert.match(stalePartial.failures[0], /stale layer debt exemption \(actualHits=1 < maxHits=2/);

  const grewBeyondCap = evaluateLayerBoundaryLedger(
    new Map([[targetPath, scanViewerLayerHitsInSource(targetPath, 'sendJson(a);\nsendJson(b);\nsendJson(c);')]]),
    [{ relPath: targetPath, rule: LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON, maxHits: 2, owner: "viewer_engineer", trackingIssue: "#11486" }],
  );
  assert.equal(grewBeyondCap.failures.length, 1);
  assert.match(grewBeyondCap.failures[0], /grew from layer debt cap 2 to 3/);

  const staleCleared = evaluateLayerBoundaryLedger(
    new Map([[targetPath, scanViewerLayerHitsInSource(targetPath, "export const clean = true;")]]),
    [{ relPath: targetPath, rule: LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON, maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" }],
  );
  assert.equal(staleCleared.failures.length, 1);
  assert.match(staleCleared.failures[0], /stale layer debt exemption \(actualHits=0, maxHits=1/);

  const missingFileDebt = evaluateLayerBoundaryLedger(new Map(), [
    { relPath: "crates/oasis7_viewer/software_safe_src/deleted_file.js", rule: LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON, maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  ]);
  assert.equal(missingFileDebt.failures.length, 1);
  assert.match(missingFileDebt.failures[0], /file is missing or not audited as production source/);
});

test("preserves UTF-16 code-unit offsets and exact line numbers after supplementary Unicode / emoji literals", () => {
  const sample = [
    'const banner = "😀😀😀😀😀😀😀😀😀😀";',
    "await reader.cancel();",
    'sendJson({ emoji: "🚀🛰️🌌" });',
  ].join("\n");
  const hits = scanViewerLayerHitsInSource(
    "crates/oasis7_viewer/software_safe_src/emoji_alignment.js",
    sample,
  );
  assert.deepEqual(hits.get(LAYER_BOUNDARY_RULES.BLOCKING_READER_CANCEL), [2]);
  assert.deepEqual(hits.get(LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON), [3]);
});
