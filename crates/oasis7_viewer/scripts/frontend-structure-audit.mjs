import { access, readFile, readdir } from "node:fs/promises";
import { basename, join, relative, resolve } from "node:path";
import { auditViewerA11yDirectory } from "./viewer-a11y-contract-audit.mjs";
import { auditViewerI18nDirectory } from "./viewer-i18n-audit.mjs";
import { auditViewerModuleGraphAndBindings, auditViewerSoftLineRatchet } from "./viewer-module-binding-audit.mjs";
import { auditViewerLayerBoundaries } from "./viewer-layer-boundary-audit.mjs";
import { auditViewerCrossLanguageContracts } from "./viewer-cross-language-contract-audit.mjs";

const viewerRoot = resolve(new URL("..", import.meta.url).pathname);
const repoRoot = resolve(viewerRoot, "..", "..");
const sourceDir = resolve(viewerRoot, "software_safe_src");
const viewerScriptsDir = resolve(viewerRoot, "scripts");
const siteAssetsDir = resolve(repoRoot, "site", "assets");
const canonicalHtmlPath = resolve(viewerRoot, "viewer.html");
const canonicalClaimEvidencePath = resolve(viewerRoot, "viewer_first_agent_claim_evidence.html");
const viewerDistDir = resolve(viewerRoot, "dist");
const distViewerBundlePath = resolve(viewerDistDir, "viewer.js");
const pixelWorldRuntimeDir = resolve(viewerDistDir, "pixel-world-bridge");
const canonicalBundlePath = resolve(viewerRoot, "viewer.js");
const canonicalBundleBanner = "// Generated canonical Viewer bundle; source truth lives in ./software_safe_src/.\n";

const PRODUCTION_SOURCE_LINE_LIMIT = 1200;
const TEST_SOURCE_LINE_LIMIT = 1200;

const knownLineDebt = new Map();

function repoRelative(path) {
  return relative(repoRoot, path).replaceAll("\\", "/");
}

function countLines(text) {
  if (text.length === 0) {
    return 0;
  }
  return text.endsWith("\n") ? text.split("\n").length - 1 : text.split("\n").length;
}

async function listMatchingFiles(dirPath, pattern, { recursive = false } = {}) {
  if (!await fileExists(dirPath)) {
    return [];
  }
  const entries = await readdir(dirPath, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const entryPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      if (recursive) {
        files.push(...await listMatchingFiles(entryPath, pattern, { recursive }));
      }
      continue;
    }
    if (entry.isFile() && pattern.test(entry.name)) {
      files.push(entryPath);
    }
  }
  return files;
}

async function listSourceFiles(dirPath) {
  return listMatchingFiles(dirPath, /\.(js|jsx|html)$/, { recursive: true });
}

function validateDebtRecord(filePath, lineCount, limit, failures) {
  const relPath = repoRelative(filePath);
  if (lineCount <= limit) {
    return null;
  }

  const debt = knownLineDebt.get(relPath);
  if (!debt) {
    failures.push(`${relPath} has ${lineCount} lines, above ${limit}, without a frontend structure debt exemption`);
    return null;
  }
  if (!debt.owner || !debt.reason || !debt.nextTrigger) {
    failures.push(`${relPath} debt exemption must include owner, reason, and nextTrigger`);
  }
  if (lineCount > debt.maxLines) {
    failures.push(`${relPath} grew from debt cap ${debt.maxLines} to ${lineCount}; split or update task evidence with a new owner-tagged exemption`);
  }
  return { relPath, lineCount, limit, ...debt };
}

async function validateLineThresholds() {
  const failures = [];
  const debtFindings = [];
  const files = [
    canonicalHtmlPath,
    ...await listSourceFiles(sourceDir),
    ...await listMatchingFiles(viewerRoot, /\.css$/),
    ...await listMatchingFiles(viewerScriptsDir, /\.mjs$/),
    ...await listMatchingFiles(siteAssetsDir, /\.(css|js)$/),
  ];
  for (const filePath of files) {
    const source = await readFile(filePath, "utf8");
    const relPath = repoRelative(filePath);
    const limit = /\.test\.(js|jsx|mjs|html)$/.test(basename(filePath))
      ? TEST_SOURCE_LINE_LIMIT
      : PRODUCTION_SOURCE_LINE_LIMIT;
    const finding = validateDebtRecord(filePath, countLines(source), limit, failures);
    if (finding) {
      debtFindings.push(finding);
    }
    if (knownLineDebt.has(relPath) && !finding) {
      failures.push(`${relPath} has a stale frontend structure debt exemption; remove it from frontend-structure-audit.mjs`);
    }
  }
  for (const relPath of knownLineDebt.keys()) {
    const filePath = resolve(repoRoot, relPath);
    if (!files.includes(filePath)) {
      failures.push(`${relPath} has a frontend structure debt exemption but is not audited as source`);
    }
  }
  const softRatchetFailures = await auditViewerSoftLineRatchet({
    repoRoot,
    auditedFiles: files,
  });
  failures.push(...softRatchetFailures);
  return { failures, debtFindings };
}

async function validateCanonicalCompatContracts() {
  const failures = [];
  const [canonicalHtml, canonicalBaseCss, canonicalClaimEvidence] = await Promise.all([
    readFile(canonicalHtmlPath, "utf8"),
    readFile(resolve(viewerRoot, "viewer_base.css"), "utf8"),
    readFile(canonicalClaimEvidencePath, "utf8"),
  ]);

  if (!canonicalHtml.includes('<script type="module" src="./viewer.js"></script>')) {
    failures.push("viewer.html must reference canonical viewer.js bundle");
  }
  if (!canonicalHtml.includes('<link rel="stylesheet" href="./viewer_base.css" />')) {
    failures.push("viewer.html must reference canonical viewer_base.css stylesheet");
  }
  if (/<style\b/i.test(canonicalHtml)) {
    failures.push("viewer.html must not contain inline <style> blocks; keep base styles in viewer_base.css");
  }
  const diagnosticStripRule = canonicalBaseCss.match(/\.command-surface__diagnostic-strip \.badge\s*\{([^}]*)\}/);
  if (!diagnosticStripRule || /(?:^|[;\s])color\s*:/.test(diagnosticStripRule[1])) {
    failures.push("diagnostic strip base styling must preserve badge status colors");
  }
  if (await fileExists(canonicalBundlePath)) {
    failures.push(`${repoRelative(canonicalBundlePath)} is a generated bundle and must live in dist only`);
  }
  for (const retiredRootAlias of [
    resolve(viewerRoot, "software_safe.html"),
    resolve(viewerRoot, "software_safe.js"),
    resolve(viewerRoot, "software_safe_first_agent_claim_evidence.html"),
  ]) {
    if (await fileExists(retiredRootAlias)) {
      failures.push(`${repoRelative(retiredRootAlias)} is a generated compatibility alias and must live in dist only`);
    }
  }
  if (!canonicalClaimEvidence.includes("eligible_balance_after:")
    || !canonicalClaimEvidence.includes("upkeep_runway_epochs:")) {
    failures.push("canonical first-agent claim evidence must include the current eligible balance and upkeep runway fields");
  }
  return failures;
}

async function fileExists(path) {
  try {
    await access(path);
    return true;
  } catch {
    return false;
  }
}

async function validateGeneratedRuntimeContracts() {
  const failures = [];
  if (!await fileExists(viewerDistDir)) {
    return failures;
  }

  const [canonicalHtml, distBundle, distCanonicalHtml] = await Promise.all([
    readFile(canonicalHtmlPath, "utf8"),
    readFile(distViewerBundlePath, "utf8").catch(() => null),
    readFile(resolve(viewerDistDir, "viewer.html"), "utf8").catch(() => null),
  ]);
  if (distBundle == null) {
    failures.push("dist/viewer.js must exist when crates/oasis7_viewer/dist exists");
  } else if (!distBundle.startsWith(canonicalBundleBanner)) {
    failures.push("dist/viewer.js must carry the generated canonical bundle banner");
  }
  if (distCanonicalHtml == null) {
    failures.push("dist/viewer.html must exist when crates/oasis7_viewer/dist exists");
  } else if (distCanonicalHtml !== canonicalHtml) {
    failures.push("dist/viewer.html must remain a finalize-managed copy of canonical viewer.html");
  }
  for (const retired of ["software_safe.html", "software_safe.js", "software_safe_first_agent_claim_evidence.html"]) {
    for (const suffix of ["", ".gz", ".br"]) {
      if (await fileExists(resolve(viewerDistDir, `${retired}${suffix}`))) {
        failures.push(`dist/${retired}${suffix} is retired and must not be emitted`);
      }
    }
  }

  for (const name of ["oasis7_browser_game_client.js", "oasis7_browser_game_client_bg.wasm"]) {
    if (!await fileExists(resolve(viewerDistDir, "browser-game-client", name))) {
      failures.push(`dist/browser-game-client/${name} must exist as a finalize-managed protocol artifact`);
    }
  }

  if (!await fileExists(pixelWorldRuntimeDir)) {
    failures.push("dist/pixel-world-bridge must exist when crates/oasis7_viewer/dist exists");
    return failures;
  }

  const rootRuntimeFiles = new Set(await readdir(pixelWorldRuntimeDir));
  if (!rootRuntimeFiles.has("pixel_world_bridge.js")) {
    failures.push("dist/pixel-world-bridge/pixel_world_bridge.js must exist as the generated runtime selector");
  }
  for (const backend of ["webgl2"]) {
    const backendDir = resolve(pixelWorldRuntimeDir, backend);
    if (!await fileExists(backendDir)) {
      failures.push(`dist/pixel-world-bridge/${backend} must exist as a finalize-managed runtime backend`);
      continue;
    }
    const backendFiles = new Set(await readdir(backendDir));
    for (const requiredFile of [
      "pixel_world_bridge.js",
      "pixel_world_bridge_bindgen.js",
      "pixel_world_bridge_bindgen_bg.wasm",
    ]) {
      if (!backendFiles.has(requiredFile)) {
        failures.push(`dist/pixel-world-bridge/${backend}/${requiredFile} must exist as a finalize-managed runtime artifact`);
      }
    }
  }
  return failures;
}

async function validateViewerI18nContracts() {
  const failures = [];
  const canonicalI18nPath = resolve(sourceDir, "viewer_i18n.js");
  if (!await fileExists(canonicalI18nPath)) {
    failures.push("crates/oasis7_viewer/software_safe_src/viewer_i18n.js must exist as the shared Viewer i18n helper");
  }
  const sourceFiles = await listMatchingFiles(sourceDir, /\.(js|jsx)$/, { recursive: true });
  for (const filePath of sourceFiles) {
    const fileName = basename(filePath);
    if (/\.test\.(js|jsx)$/.test(fileName) || filePath === canonicalI18nPath) {
      continue;
    }
    const content = await readFile(filePath, "utf8");
    if (/(?:^|\n)\s*(?:export\s+)?function\s+tr\s*\(/.test(content)) {
      failures.push(`${repoRelative(filePath)} declares a duplicate local function tr(); import tr from ./viewer_i18n.js instead`);
    }
  }
  const [navSource, appSource] = await Promise.all([
    readFile(resolve(sourceDir, "viewer_navigation.jsx"), "utf8"),
    readFile(resolve(sourceDir, "viewer_app.jsx"), "utf8"),
  ]);
  if (!navSource.includes('data-testid="viewer-locale-toggle"') || !navSource.includes('data-viewer-global-control="locale"')) {
    failures.push('viewer_navigation.jsx must expose data-testid="viewer-locale-toggle" inside GlobalViewerLocaleSwitch');
  }
  if (!appSource.includes("<GlobalViewerLocaleSwitch") || !appSource.includes("onToggleLocale=")) {
    failures.push("viewer_app.jsx must mount GlobalViewerLocaleSwitch with onToggleLocale in the fullscreen shell");
  }
  failures.push(...await auditViewerI18nDirectory(sourceDir, repoRoot));
  return failures;
}

const lineAudit = await validateLineThresholds();
const compatFailures = await validateCanonicalCompatContracts();
const i18nFailures = await validateViewerI18nContracts();
const layerBoundaryAudit = await auditViewerLayerBoundaries({ repoRoot });
const a11yFailures = await auditViewerA11yDirectory(sourceDir, repoRoot);
const moduleBindingFailures = await auditViewerModuleGraphAndBindings(sourceDir, repoRoot);
const generatedRuntimeFailures = await validateGeneratedRuntimeContracts();
const crossLanguageContractFailures = await auditViewerCrossLanguageContracts({ repoRoot });
const failures = [
  ...moduleBindingFailures,
  ...lineAudit.failures,
  ...compatFailures,
  ...i18nFailures,
  ...layerBoundaryAudit.failures,
  ...a11yFailures,
  ...generatedRuntimeFailures,
  ...crossLanguageContractFailures,
];

if (failures.length > 0) {
  console.error("frontend structure audit failed:");
  for (const failure of failures) {
    console.error(`- ${failure}`);
  }
  process.exit(1);
}

console.log("frontend structure audit passed");
for (const finding of lineAudit.debtFindings) {
  console.log(
    `debt: ${finding.relPath} lines=${finding.lineCount}/${finding.limit} owner=${finding.owner} next=${finding.nextTrigger}`,
  );
}
