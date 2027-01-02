import { access, readFile, readdir } from "node:fs/promises";
import { basename, extname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { lineNumberAt, scanJsxAndCode } from "./viewer-a11y-contract-audit.mjs";

export const LAYER_BOUNDARY_RULES = Object.freeze({
  BLOCKING_READER_CANCEL: "blocking-reader-cancel",
  L0_RAW_INDEXEDDB_OPEN: "l0-raw-indexeddb-open",
  L0_RAW_STREAM_READER: "l0-raw-stream-reader",
  L0_RAW_SET_INTERVAL: "l0-raw-set-interval",
  L1_RAW_SEND_JSON: "l1-raw-send-json",
  L2_WILDCARD_LEGACY_CORE_REEXPORT: "l2-wildcard-legacy-core-reexport",
  L3_JSX_LEGACY_CORE_IMPORT: "l3-jsx-legacy-core-import",
  L3_JSX_RAW_WEB_STORAGE: "l3-jsx-raw-web-storage",
  PROD_TEST_FIXTURE_JS_BRIDGE_IMPORT: "prod-test-fixture-js-bridge-import",
});

const VALID_RULE_SET = new Set(Object.values(LAYER_BOUNDARY_RULES));
const ZERO_TOLERANCE_RULES = new Set([
  LAYER_BOUNDARY_RULES.BLOCKING_READER_CANCEL,
  LAYER_BOUNDARY_RULES.L2_WILDCARD_LEGACY_CORE_REEXPORT,
  LAYER_BOUNDARY_RULES.PROD_TEST_FIXTURE_JS_BRIDGE_IMPORT,
]);

const TEST_FIXTURE_JS_BRIDGE_HOSTS = new Set([
  "crates/oasis7_viewer/software_safe_src/pixel_world_bevy_bridge.js",
  "crates/oasis7_viewer/software_safe_src/pixel_world_bevy_bridge_layers.js",
]);

/**
 * Flat-gateway L0 primitive hosts explicitly re-exported by
 * `software_safe_src/runtime_primitives/*` (#11493) so unbundled raw-H2 gateway
 * entrypoints can share the exact same L0 implementations without top-level
 * directory traversal issues. Each host is authorized ONLY for its dedicated L0 rule.
 */
const L0_DELEGATED_PRIMITIVE_HOSTS = new Map([
  ["crates/oasis7_viewer/software_safe_src/browser_game_identity.js", new Set([LAYER_BOUNDARY_RULES.L0_RAW_INDEXEDDB_OPEN])],
  ["crates/oasis7_viewer/software_safe_src/browser_game_protocol.js", new Set([LAYER_BOUNDARY_RULES.L0_RAW_STREAM_READER])],
]);

/**
 * Monotonically non-increasing baseline exemption ledger for pre-existing
 * callers slated for migration in #11486 / #11980.
 */
export const KNOWN_LAYER_DEBT = Object.freeze([]);

export function classifyViewerLayer(relPath) {
  const normalized = relPath.replaceAll("\\", "/");
  if (normalized.startsWith("crates/oasis7_viewer/software_safe_src/runtime_primitives/")) return "L0";
  if (normalized.startsWith("crates/oasis7_viewer/software_safe_src/transport_session/")) return "L1";
  if (normalized.startsWith("crates/oasis7_viewer/software_safe_src/domain_models/")) return "L2";
  if (
    normalized.startsWith("crates/oasis7_viewer/software_safe_src/surfaces/")
    || normalized.endsWith(".jsx")
  ) {
    return "L3";
  }
  return "UNLAYERED";
}

export function isAuditedProductionSource(relPath) {
  const normalized = relPath.replaceAll("\\", "/");
  const fileName = basename(normalized);
  if (/\.test\.(js|jsx|mjs|cjs)$/.test(fileName) || /(?:^|_)test_support\.(js|jsx|mjs|cjs)$/.test(fileName)) {
    return false;
  }
  if (normalized.split("/").includes("test_support")) return false;
  const ext = extname(fileName);
  return ext === ".js" || ext === ".jsx";
}

function collectRegexOffsets(codeOnly, pattern) {
  const offsets = [];
  const flags = pattern.flags.includes("g") ? pattern.flags : `${pattern.flags}g`;
  const re = new RegExp(pattern.source, flags);
  for (const match of codeOnly.matchAll(re)) {
    offsets.push(match.index ?? 0);
  }
  return offsets;
}

const READER_BINDING_RE = /\b([A-Za-z_$][\w$]*)\s*=\s*[^;{}]*?(?:\?\.\s*|\.\s*)getReader\s*(?:\?\.\s*)?\(/g;
const BLOCKING_NAMED_READER_CANCEL_RE = /\bawait\s*\(*\s*(?:[A-Za-z_$][\w$]*\s*(?:\?\.\s*|\.\s*))*[\w$]*[Rr]eader[\w$]*\s*(?:\?\.\s*|\.\s*)cancel\s*(?:\?\.\s*)?\(/g;
const BLOCKING_CHAINED_READER_CANCEL_RE = /\bawait\s*\(*\s*[^;{}]*?(?:\?\.\s*|\.\s*)getReader\s*(?:\?\.\s*)?\(\s*\)\s*(?:\?\.\s*|\.\s*)cancel\s*(?:\?\.\s*)?\(/g;
const RAW_INDEXEDDB_OPEN_RE = /\b(?:indexedDB|indexedDBRef|idb|idbFactory)\s*(?:\?\.\s*|\.\s*)open\s*(?:\?\.\s*)?\(/g;
const RAW_STREAM_READER_RE = /(?:\?\.\s*|\.\s*)getReader\s*(?:\?\.\s*)?\(/g;
const RAW_SET_INTERVAL_RE = /\bsetInterval\s*(?:\?\.\s*)?\(/g;
const RAW_SEND_JSON_RE = /\bsendJson\s*(?:\?\.\s*)?\(/g;
const RAW_WEB_STORAGE_RE = /\b(?:localStorage|sessionStorage)\b/g;
const LEGACY_CORE_SPECIFIER_RE = /(?:^|\/)legacy_core(?:\.js)?(?:[?#].*)?$/;
const WILDCARD_LEGACY_CORE_REEXPORT_RE = /\bexport\s*\*\s*(?:as\s+[A-Za-z_$][\w$]*\s+)?from\s*["'][^"']*legacy_core(?:\.js)?(?:[?#][^"']*)?["']/g;
const TEST_FIXTURE_JS_BRIDGE_SPECIFIER_RE = /(?:^|\/)pixel_world_bevy_bridge(?:_layers)?(?:\.js)?(?:[?#].*)?$/;

function escapeRegexIdent(ident) {
  return ident.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function findBlockingReaderCancelLines(codeOnly, lineStarts) {
  const hitOffsets = new Set([
    ...collectRegexOffsets(codeOnly, BLOCKING_NAMED_READER_CANCEL_RE),
    ...collectRegexOffsets(codeOnly, BLOCKING_CHAINED_READER_CANCEL_RE),
  ]);
  const readerIdents = new Set();
  for (const match of codeOnly.matchAll(READER_BINDING_RE)) {
    readerIdents.add(match[1]);
  }
  for (const ident of readerIdents) {
    const escaped = escapeRegexIdent(ident);
    const aliasRe = new RegExp(
      `\\bawait\\s*\\(*\\s*(?:[A-Za-z_$][\\w$]*\\s*(?:\\?\\.\\s*|\\.\\s*))*${escaped}\\s*(?:\\?\\.\\s*|\\.\\s*)cancel\\s*(?:\\?\\.\\s*)?\\(`,
      "g",
    );
    for (const offset of collectRegexOffsets(codeOnly, aliasRe)) {
      hitOffsets.add(offset);
    }
  }
  return Array.from(hitOffsets)
    .sort((a, b) => a - b)
    .map((offset) => lineNumberAt(lineStarts, offset));
}

export function scanViewerLayerHitsInSource(relPath, source) {
  const normalized = relPath.replaceAll("\\", "/");
  const layer = classifyViewerLayer(normalized);
  const { codeOnly, moduleSpecifiers, lineStarts } = scanJsxAndCode(source);
  const hitsByRule = new Map();

  const recordLines = (rule, lines) => {
    if (lines.length > 0) hitsByRule.set(rule, lines);
  };
  const recordPattern = (rule, pattern) => {
    recordLines(
      rule,
      collectRegexOffsets(codeOnly, pattern).map((offset) => lineNumberAt(lineStarts, offset)),
    );
  };

  recordLines(
    LAYER_BOUNDARY_RULES.BLOCKING_READER_CANCEL,
    findBlockingReaderCancelLines(codeOnly, lineStarts),
  );

  if (!TEST_FIXTURE_JS_BRIDGE_HOSTS.has(normalized)) {
    const bridgeImportLines = moduleSpecifiers
      .filter((entry) => TEST_FIXTURE_JS_BRIDGE_SPECIFIER_RE.test(entry.specifier))
      .map((entry) => lineNumberAt(lineStarts, entry.offset));
    recordLines(LAYER_BOUNDARY_RULES.PROD_TEST_FIXTURE_JS_BRIDGE_IMPORT, bridgeImportLines);
  }

  if (layer !== "L0") {
    const delegatedL0Rules = L0_DELEGATED_PRIMITIVE_HOSTS.get(normalized);
    if (!delegatedL0Rules?.has(LAYER_BOUNDARY_RULES.L0_RAW_INDEXEDDB_OPEN)) {
      recordPattern(LAYER_BOUNDARY_RULES.L0_RAW_INDEXEDDB_OPEN, RAW_INDEXEDDB_OPEN_RE);
    }
    if (!delegatedL0Rules?.has(LAYER_BOUNDARY_RULES.L0_RAW_STREAM_READER)) {
      recordPattern(LAYER_BOUNDARY_RULES.L0_RAW_STREAM_READER, RAW_STREAM_READER_RE);
    }
    if (!delegatedL0Rules?.has(LAYER_BOUNDARY_RULES.L0_RAW_SET_INTERVAL)) {
      recordPattern(LAYER_BOUNDARY_RULES.L0_RAW_SET_INTERVAL, RAW_SET_INTERVAL_RE);
    }
  }

  if (layer !== "L1") {
    recordPattern(LAYER_BOUNDARY_RULES.L1_RAW_SEND_JSON, RAW_SEND_JSON_RE);
  }

  if (layer === "L2") {
    // Check raw source against lineStarts while skipping commented lines via scanJsxAndCode offsets:
    // Note: scanJsxAndCode replaces string literals in codeOnly, so match against raw `source`
    // gated by verifying a matching `legacy_core` module specifier at or near the export line.
    const legacySpecifierLines = new Set(
      moduleSpecifiers
        .filter((entry) => LEGACY_CORE_SPECIFIER_RE.test(entry.specifier))
        .map((entry) => lineNumberAt(lineStarts, entry.offset)),
    );
    const wildcardLines = [];
    for (const match of source.matchAll(WILDCARD_LEGACY_CORE_REEXPORT_RE)) {
      const startLine = lineNumberAt(lineStarts, match.index ?? 0);
      const endLine = lineNumberAt(lineStarts, (match.index ?? 0) + match[0].length);
      for (let line = startLine; line <= endLine; line += 1) {
        if (legacySpecifierLines.has(line)) {
          wildcardLines.push(startLine);
          break;
        }
      }
    }
    recordLines(LAYER_BOUNDARY_RULES.L2_WILDCARD_LEGACY_CORE_REEXPORT, wildcardLines);
  }

  if (layer === "L3") {
    const legacyImportLines = moduleSpecifiers
      .filter((entry) => LEGACY_CORE_SPECIFIER_RE.test(entry.specifier))
      .map((entry) => lineNumberAt(lineStarts, entry.offset));
    recordLines(LAYER_BOUNDARY_RULES.L3_JSX_LEGACY_CORE_IMPORT, legacyImportLines);
    recordPattern(LAYER_BOUNDARY_RULES.L3_JSX_RAW_WEB_STORAGE, RAW_WEB_STORAGE_RE);
  }

  return hitsByRule;
}

export function evaluateLayerBoundaryLedger(auditedFilesMap, debtEntries = KNOWN_LAYER_DEBT) {
  const failures = [];
  const debtFindings = [];
  const debtIndex = new Map();

  for (const entry of debtEntries) {
    const relPath = String(entry?.relPath || "").replaceAll("\\", "/");
    const rule = String(entry?.rule || "");
    const key = `${relPath}::${rule}`;
    if (!relPath || !VALID_RULE_SET.has(rule)) {
      failures.push(`invalid knownLayerDebt entry (${relPath || "<missing-path>"}, rule=${rule || "<missing-rule>"})`);
      continue;
    }
    if (ZERO_TOLERANCE_RULES.has(rule)) {
      failures.push(`${relPath} [${rule}] cannot be exempted in knownLayerDebt; zero-tolerance rule must be fixed immediately`);
      continue;
    }
    if (debtIndex.has(key)) {
      failures.push(`duplicate knownLayerDebt entry for ${relPath} [${rule}]`);
      continue;
    }
    if (!entry.owner || !entry.trackingIssue || !Number.isInteger(entry.maxHits) || entry.maxHits <= 0) {
      failures.push(`${relPath} [${rule}] layer debt exemption must specify positive integer maxHits, owner, and trackingIssue`);
      continue;
    }
    debtIndex.set(key, { ...entry, relPath, rule });
  }

  for (const relPath of Array.from(auditedFilesMap.keys()).sort()) {
    const hitsByRule = auditedFilesMap.get(relPath);
    for (const rule of Object.values(LAYER_BOUNDARY_RULES)) {
      const lines = hitsByRule.get(rule) || [];
      const actualHits = lines.length;
      const debt = debtIndex.get(`${relPath}::${rule}`);

      if (actualHits === 0) {
        if (debt) {
          failures.push(
            `${relPath} [${rule}] has a stale layer debt exemption (actualHits=0, maxHits=${debt.maxHits}, tracking=${debt.trackingIssue}); remove it from KNOWN_LAYER_DEBT`,
          );
        }
        continue;
      }
      if (!debt) {
        failures.push(
          `${relPath}:${lines.join(",")} [${rule}] unauthorized cross-layer primitive usage (${actualHits} hit(s)) without a knownLayerDebt exemption`,
        );
        continue;
      }
      if (actualHits > debt.maxHits) {
        failures.push(
          `${relPath}:${lines.join(",")} [${rule}] grew from layer debt cap ${debt.maxHits} to ${actualHits} (tracking=${debt.trackingIssue}); migrate to owning layer instead of adding raw calls`,
        );
        continue;
      }
      if (actualHits < debt.maxHits) {
        failures.push(
          `${relPath}:${lines.join(",")} [${rule}] has a stale layer debt exemption (actualHits=${actualHits} < maxHits=${debt.maxHits}, tracking=${debt.trackingIssue}); ratchet maxHits down to ${actualHits}`,
        );
        continue;
      }
      debtFindings.push({
        relPath,
        rule,
        actualHits,
        maxHits: debt.maxHits,
        owner: debt.owner,
        trackingIssue: debt.trackingIssue,
      });
    }
  }

  for (const debt of debtIndex.values()) {
    if (!auditedFilesMap.has(debt.relPath)) {
      failures.push(
        `${debt.relPath} [${debt.rule}] has a stale layer debt exemption: file is missing or not audited as production source`,
      );
    }
  }

  return { failures, debtFindings };
}

async function fileExists(targetPath) {
  try {
    await access(targetPath);
    return true;
  } catch {
    return false;
  }
}

async function collectProductionFiles(dirPath, repoRoot) {
  if (!await fileExists(dirPath)) return [];
  const entries = await readdir(dirPath, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const entryPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      files.push(...await collectProductionFiles(entryPath, repoRoot));
      continue;
    }
    if (!entry.isFile()) continue;
    const relPath = relative(repoRoot, entryPath).replaceAll("\\", "/");
    if (isAuditedProductionSource(relPath)) files.push({ filePath: entryPath, relPath });
  }
  return files;
}

export async function auditViewerLayerBoundaries({
  repoRoot,
  sourceDirs,
  debtEntries = KNOWN_LAYER_DEBT,
} = {}) {
  const resolvedViewerRoot = resolve(new URL("..", import.meta.url).pathname);
  const resolvedRepoRoot = repoRoot ? resolve(repoRoot) : resolve(resolvedViewerRoot, "..", "..");
  const targetDirs = sourceDirs || [
    resolve(resolvedRepoRoot, "crates", "oasis7_viewer", "software_safe_src"),
    resolve(resolvedRepoRoot, "site", "assets"),
  ];
  const auditedFilesMap = new Map();
  for (const dirPath of targetDirs) {
    for (const { filePath, relPath } of await collectProductionFiles(dirPath, resolvedRepoRoot)) {
      auditedFilesMap.set(relPath, scanViewerLayerHitsInSource(relPath, await readFile(filePath, "utf8")));
    }
  }
  return evaluateLayerBoundaryLedger(auditedFilesMap, debtEntries);
}

const isDirectCli = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectCli) {
  const result = await auditViewerLayerBoundaries();
  if (result.failures.length > 0) {
    console.error("viewer layer boundary audit failed:");
    for (const failure of result.failures) console.error(`- ${failure}`);
    process.exit(1);
  }
  console.log(`viewer layer boundary audit passed (${result.debtFindings.length} tracked baseline debt entries)`);
}
