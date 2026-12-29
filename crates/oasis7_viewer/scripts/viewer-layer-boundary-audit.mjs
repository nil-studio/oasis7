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
  L3_JSX_LEGACY_CORE_IMPORT: "l3-jsx-legacy-core-import",
  L3_JSX_RAW_WEB_STORAGE: "l3-jsx-raw-web-storage",
});

const VALID_RULE_SET = new Set(Object.values(LAYER_BOUNDARY_RULES));
const ZERO_TOLERANCE_RULES = new Set([LAYER_BOUNDARY_RULES.BLOCKING_READER_CANCEL]);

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
 * callers slated for migration in #11486.
 */
export const KNOWN_LAYER_DEBT = Object.freeze([
  // L0 raw setInterval( callers remaining after #11493 -> migrate to software_safe_src/runtime_primitives/ (#11486)
  { relPath: "crates/oasis7_viewer/software_safe_src/legacy_core.js", rule: "l0-raw-set-interval", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_visual_fixture.js", rule: "l0-raw-set-interval", maxHits: 2, owner: "viewer_engineer", trackingIssue: "#11486" },

  // L1 raw sendJson( callers -> migrate to software_safe_src/transport_session/ (#11486)
  { relPath: "crates/oasis7_viewer/software_safe_src/fragment_refill_preview_request.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/governance_vote_quote_integration.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/legacy_core.js", rule: "l1-raw-send-json", maxHits: 6, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/market_quote_decision_integration.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/power_sale_quote_request.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/power_survival_quote_request.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/product_validation_quote_request.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/schedule_recipe_quote_request.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/transfer_material_quote_request.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_authoritative_recovery_module.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_canonical_goal_module.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_canonical_owner_read_module.js", rule: "l1-raw-send-json", maxHits: 2, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_gameplay_action_module.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_hosted_auth_lifecycle_module.js", rule: "l1-raw-send-json", maxHits: 2, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_live_control_and_auth_proof_module.js", rule: "l1-raw-send-json", maxHits: 4, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_prompt_request_module.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_safe_alternative_module.js", rule: "l1-raw-send-json", maxHits: 2, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_semantic_queue_chat_module.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_session_register_module.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_ws_transport_module.js", rule: "l1-raw-send-json", maxHits: 3, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/war_declaration_quote_integration.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/world_feed_transport.js", rule: "l1-raw-send-json", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },

  // L3 (.jsx) direct legacy_core.js imports -> migrate to domain_models/viewer_state_selectors.js (#11486)
  { relPath: "crates/oasis7_viewer/software_safe_src/beacon_crisis_inspector_card.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/command_schematic_telemetry.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_canvas_renderer.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_focus_command_surface.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_host.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_host_diagnostics.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_radar_minimap.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_renderer_targets.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_spatial_inspection.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/pixel_world_visual_clarity.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/reprioritize_action_form.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/targets_beacons_crises_section.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_agent_claim_panel.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_app.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_command_tactical_cards.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_details_panel.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_hosted_login_gate.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_interaction_advanced_panels.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_interaction_panel.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_starter_oc_panels.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_targets_panel.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_ui_cards.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_world_diagnostics_section.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
  { relPath: "crates/oasis7_viewer/software_safe_src/viewer_world_stage_hero.jsx", rule: "l3-jsx-legacy-core-import", maxHits: 1, owner: "viewer_engineer", trackingIssue: "#11486" },
]);

export function classifyViewerLayer(relPath) {
  const normalized = relPath.replaceAll("\\", "/");
  if (normalized.startsWith("crates/oasis7_viewer/software_safe_src/runtime_primitives/")) return "L0";
  if (normalized.startsWith("crates/oasis7_viewer/software_safe_src/transport_session/")) return "L1";
  if (normalized.startsWith("crates/oasis7_viewer/software_safe_src/domain_models/")) return "L2";
  if (normalized.endsWith(".jsx")) return "L3";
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
